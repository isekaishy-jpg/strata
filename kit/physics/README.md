# `kit.physics`: kinematic bodies, meshes and pogo movement

Reference for Strata `v1.8.1`: what the kit holds and what it expects of its caller. For signatures and edge cases, read the modules in [this folder](.), or run `strata doc` on one (`strata doc kit/physics/broadphase.str`).

Pure Strata, Y up, meters and seconds. The caller owns a slice of bodies. Every module runs without a window or GPU, and without heap allocations while ticking.

```strata
use kit.math.linalg as v
use kit.physics.world
use kit.physics.pogo

up fn main() -> i64 {
    var bodies: [2]world.Body = [
        world.plane(v.Vec3 {},v.vec3(0.0,1.0,0.0)),
        world.box(v.vec3(-2.0,0.0,2.0),v.vec3(2.0,0.22,4.0)),
    ]
    var player = pogo.spawn(v.Vec3 {},pogo.Tuning {})
    let dt = 1.0/120.0
    loop frame in 0..120 {
        let input = pogo.Input { wish:v.vec3(0.0,0.0,1.0), jump: frame == 80 }
        assert(player.tick(bodies[0..2],input,dt))
        world.advance(bodies[0..2],dt)
    }
    return 0
}
```

## Integration

1. Set linear and angular velocities (`velocity`, `angular_velocity`) for moving/rotating platforms. Leave bodies at their start poses for the tick.
2. Tick every controller against the same slice (and optional `broadphase.Space` / `mesh.TriMesh`). Pass a world-space XZ wish vector with magnitude 0 to 1, held jump state, optional sprint, and optional crouch. The controller handles jump edges, buffering and coyote time. Use a 120 Hz fixed step for predictable input. A tick subdivides up to 100 ms into steps of at most 1/120 s. Invalid durations return false without changing state.
3. Call `world.advance` once per simulation interval, after all controllers.
4. **Stable support IDs**: If the caller compacts, deletes, or reuses slots in the `bodies` slice between ticks (e.g. an active-collider proxy export), pass parallel stable caller IDs via `Controller.tick_scene_ids(bodies, ids, space, tri_mesh, input, dt)` (or call `Controller.remap_ground(ids)` before ticking). `Controller.ground_id` preserves the stable support identity across slice compaction and retires stale carrier state when a slot is deleted or reused by a different object.
5. Use `center` for camera and collision. `feet()` returns the nominal foot position, including spring travel. `eye_pos()` returns `center + (0, 0.58, 0)` (standing eye height 1.64 m). Ground contact is sampled at the start of each substep. Read `jumped`, `landed`, `wall`, `ceiling`, `blocked`, `last_contact`, and `last_wall_contact` after ticking. A blocked solve exhausted the collision iteration budget.

## Profiles, compatibility defaults, and limits

- **Compatibility defaults (`pogo.Tuning {}`)**: Preserves legacy center-ray behavior (`support_radius = 0.0`, `step_down = 0.0`, `step_up = 0.0`) so existing callers and scenes see zero surprise behavior changes.
- **Recommended gameplay profile (`pogo.Tuning.grounded_profile()`)**: Enables opt-in:
  - `support_radius = 0.14`: Safe footprint support recovery (4 cardinal probes requiring `>= 2` walkable hits) so localized 2 mm cracks/seams produce zero air ticks while single-sided cliff overhangs still depart cleanly.
  - `step_down = 0.24`: Controlled stair descent probe when grounded and not jumping (keeps 14–22 cm stairs grounded while genuine `>= 0.50 m` drops still enter real airtime).
  - `step_up = 0.25`: Predictable vertical riser cap enforced by a step-guard capsule during grounded slides (clears `<= 23 cm` risers and stops cleanly at `>= 27 cm` risers while still walking smoothly up ramps).
- **Rider motion & yaw convention**: Positive `angular_velocity` rotates clockwise looking from `+Y`, with `point_velocity = (vx + w*rz, vy, vz - w*rx)`. Grounded riders on rotating platforms use exact finite chord transport through collision and receive exact instantaneous tangent velocity on jump takeoff. Landing on a moving deck applies carrier velocity once (`< 0.001 m/s` error).
- **Query tie ordering**: `world.{cast,down,raycast}`, `Space.{cast,down,raycast}`, and `TriMesh.{cast,down,raycast}` (both linear and BVH paths) share the same deterministic tie rule: **earliest hit fraction -> deeper penetration depth -> lower original index**, with exact parallel-axis slab handling on AABB faces.
- **Coherent contact provenance**: `world.Motion` and `pogo.Controller` expose `last_contact: ContactInfo` and `wall_contact` / `last_wall_contact: ContactInfo` (`ContactKind.None | Body | Mesh`, `index`, `normal`). When the active contact is a `TriMesh`, `last_hit_body` is explicitly `null` so consumers never pair a mesh normal with a stale body index.
- **Multi-plane solver & dynamic coupling (Box3D / Jolt / Quake)**:
  - `world.CollisionPlane`, `world.solve_planes`, `world.clip_vector`, and `world.collect_planes` support rigid (`push_limit = 1e30`) and soft/yielding (`push_limit` finite, `clip_velocity = false`) obstacles in up to 20 projected Gauss-Seidel iterations.
  - Per-body `inv_mass`, `can_push`, `push_limit`, `clip_velocity`, and `friction` feed exact push impulses into `Controller.pushes[0..push_count]` (capped by `Tuning.max_push_force`), while `Controller.support_impulse` / `support_point` report downward pogo reaction on dynamic floors/seesaws.
  - `Tuning` adds `max_compression_accel`, `max_tension_accel` (`< 0` = zero-suction ledge), `gravity_scale`, `stop_speed` (Quake braking), `enable_skirt_pogo` (8-ray octagon skirt), `predictive_margin` (predictive contact scan), and `up_axis` (`Controller.set_up` for planetary/wall-run gravity).
  - `Controller.launch(delta_vel)` detaches the pogo spring for jump pads/knockback; `Controller.sync_inner_body(&body)` mirrors the capsule to an external rigid-body solver; `Controller.add_ignore` / `clear_ignores` filters up to 4 body indices; `TriMesh.smooth_internal_edges` mitigates ghost snags on tiled walkable meshes.

## Modules and threading

- `kit.physics.world`: `Body` (box, yaw-rotated box, plane), `Capsule`, `cast` (swept capsule against translating and Y-rotating bodies with conservative approach bound + bisection fallback), `slide` (impact-time `point_velocity`, 2-plane crease projection, steep-slope anti-climb), `down`, `raycast`, `overlap`, and `advance`.
- `kit.physics.broadphase`: `Space` 3D BVH broadphase indexing static boxes (including yaw-rotated static boxes via exact `Body.world_aabb`), moving/rotating bodies, and infinite planes with `cast`, `down`, `raycast`, `overlap`, and `slide` at zero steady-state allocations per tick. Single-owner (holds internal scratch).
- `kit.physics.pogo`: `Controller`, the spring-suspended character mover above: `spawn`, `tick`, `tick_scene`, `tick_scene_ids`, `launch`, and `Tuning`.
- `kit.physics.mesh`: `TriMesh` static indexed triangle mesh collision (BVH-accelerated + linear oracles) with segment-triangle closest points, double-sided capsule sweeps, Moller-Trumbore `raycast`, degenerate rejection, and seam-tolerant downward support rays. After `build()`, `TriMesh` is read-only and safe to query from many threads concurrently (depth bounded to <= 56).

## Verification

Run from the Strata root (`STRATA_HOME` set to repo root):
```powershell
.\target\release\strata.exe test tests\physics_pogo.str --both --no-cache
.\target\release\strata.exe test tests\physics_kit_ext.str --both --no-cache
.\target\release\strata.exe test tests\physics_p2_regressions.str --both --no-cache
.\target\release\strata.exe test tests\physics_p2_grounded.str --both --no-cache
.\target\release\strata.exe test tests\physics_p3_box3d.str --both --no-cache
.\target\release\strata.exe run examples\physics_bench.str
```
