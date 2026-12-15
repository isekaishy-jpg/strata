# kit.jobs Jobs 2: progress ledger

Owner: Claude (Opus), working from the Jobs 2 handoff.
Strata root: `C:/Users/Weaver/.gemini/antigravity/scratch/strata`. Engine: `C:/Users/Weaver/Documents/GitHub/Strata3D`.
Backups of every changed file: `Strata3D/build/jobs2_backups/<gate>/` (git-ignored; this checkout has no Git).

## Gate 0: baseline and API sketch (done)

**Toolchain:** `strata 1.7.0`, build `a3d5bed2b682f8aa` (`target/release/strata.exe` built 2026-12-13 21:21). Host: 6 logical CPUs; `jobs.default_workers()` = 5.

**Existing pool regressions:** `strata test tests/jobs_pool.str --both --no-cache --timeout 30` gives 9 passed (release) and 9 passed (debug).

**Engine baseline:** standalone pool, 5 workers, 3 runs each, Strata3D `terrain_bench.exe` and `TerrainLab.exe`.

| Measurement | Values |
|---|---|
| 36-chunk mixed-LOD region, serial | 56.3 / 59.8 / 68.3 ms |
| 36-chunk region, pooled | 14.6 / 15.9 / 22.4 ms |
| Promoting edit, serial | 18.1 / 18.3 / 19.5 ms |
| Promoting edit, pooled | 8.8 / 8.9 / 10.8 ms |
| Volumetric arch chunk (median of 9) | 12.8–13.8 ms |
| Nav edit sync | 15.2–16.3 ms (2 tiles) |
| Windowed flight, 280 m, 144 builds | p95 1.19–1.27 ms, p99 1.49–1.67 ms, worst 1.99–2.44 ms |
| Lab startup (121 chunks) | 31 ms |

**Decisions:** recorded in `DESIGN.md`. In short:
- one runtime module plus an algorithms module
- the standalone pool is untouched
- fixed per-class record quotas, one scheduler lock to start with
- edges only from admitted tasks or sealed groups

## Gate status

| Gate | Status | Evidence |
|---|---|---|
| 0 Baseline and API sketch | done | this file, `DESIGN.md` |
| 1 Runtime, lanes, startup | done | `tests/jobs_runtime.str` (gate 1 tests), 12/12 with gate 2, `--both --no-cache`, 8 extra fresh repeats with 0 failures |
| 2 Owned lifecycle, admission | done | same suite; checkpoint `build/jobs2_backups/gate2_green/` |
| 3 Scoped ranges, owner join, helping | done | `tests/jobs_scope.str` 11/11 `--both --no-cache`, 10 extra fresh repeats with 0 failures; checkpoint `gate3_green/` |
| 4 Groups, dependencies, outcomes | done | `tests/jobs_graph.str` 11/11 `--both --no-cache`; all four suites ×8 `--both` with 0 failures; checkpoint `gate4_green/` |
| 5 Delivery and shutdown | done | `tests/jobs_delivery.str` 10/10 `--both --no-cache`; all five suites ×8 `--both`; checkpoint `gate5_green/` |
| 6 Scheduling policy and metrics | done | `tests/jobs_sched.str` 7/7 `--both --no-cache`; all six suites ×6 `--both` with 0 failures; checkpoint `gate6_green/` |
| 7 Algorithms and standalone consumers | done | `tests/jobs_parallel.str` 6/6 `--both --no-cache`; `examples/jobs_basic.str` and `examples/jobs_image_baker.str` run clean; all seven suites ×5 `--both`; checkpoint `gate7_green/` |
| 8 Opt-in terrain consumer | done | Strata3D `tools/src/jobs_terrain_checks.str` 20/20, 3 of 3 runs; `terrain.ps1` (all existing suites, route, Vulkan headless, smoke) passes with the hook; engine backups in `Strata3D/build/jobs2_backups/gate8_start/` |
| 9 Hardening, profiling, docs | done | `tests/run_jobs.ps1` Full / Soak / Bench (below); `Strata3D/jobs.ps1 all` OK; README, DESIGN, this file and the engine handoff are current |

## Gates 1–2: runtime, lanes, startup, owned tasks, admission

**Source:** `kit/jobs/runtime.str` (new). `kit/jobs/pool.str` gained `scratch_release_thread_public()` only.

**Test command:** `target/release/strata.exe test tests/jobs_runtime.str --both --no-cache --timeout 60`

**Covered:**
- the budget split table for 0–8 workers
- exact counts
- profiles for budgets 0, 1 and 2, Low aliasing, and the explicit shared single worker
- invalid configurations refused before any thread starts
- startup failure injected at each of 6 worker indices, unwound with `testing.alloc` showing zero leaks
- 100 create/run/destroy cycles with zero leaks
- value, error-code and payload results, with take-once
- stale, released, reused-slot and foreign-runtime handles
- payloads dropped exactly once, on release or destroy
- `Full` under a 4-record quota: 50 rejections, nothing run or cleaned, other classes unaffected, capacity returns
- `submit_or_run` inline only for CallerSafe work under `Full`
- cancellation before claim, while running and after publication
- capacity isolation: a High probe settles while every Mid and Low worker is parked and their quotas are full
- a worker refused for `wait` and `destroy` on its own runtime

**Decisions:**
- One scheduler mutex, a condition variable per class for "work available", and one for state changes.
- Records live in a fixed array with per-class free lists, so Low exhaustion never touches High records.
- `wait` returns at **publication**, so it never needs the owner to pump.
- A cancelled-before-claim task stays in its queue with a suppressed flag. A worker settles it by running only the cleanup, which avoids unlinking from a singly linked band. Its record is held until a worker reaches it (documented).
- OS priority: -1, 0 or 1 per class, applied with `SetThreadPriority`. Failures are reported in `Effective.priority_applied`, not fatal.

## Gate 3: scoped work

**Source:** `Runtime.parallel_for`, `parallel_ranges`, `range_plan` and `join_with_owner`, with `ScopeOpts` (eligibility, grain, serial threshold, urgency) and `ScopeStatus`.

**Test command:** `strata test tests/jobs_scope.str --both --no-cache --timeout 60`

**Covered:**
- exactly-once coverage for budgets 0, 1, 3 and 5 and sizes from 1 to 100,000
- ranges disjoint, complete, and matching `range_plan`
- depth-5 nesting from an external caller and from inside a task of another class, with quotas of 1 and 2 records
- `join_with_owner`: the caller branch once, on the caller, and serial order caller then worker when no helper can be offered
- `WorkerOnly` scopes: never run on an outside caller; `WrongContext` across classes; `UnsupportedLane`; `Full` when nobody could run them
- `CallerSafe` on a disabled lane runs serially
- outer scratch intact across nested item scopes on all threads
- a body leaving a scratch scope open panics (an `expects panic` test)
- 3,000 back-to-back scopes on reused stack data
- one allocation per call, the same for 10 or 100,000 items
- bit-identical output to a serial loop
- unclaimed helpers reclaimed when the call returns

**Decisions:**
- Helpers are ordinary records of the scope's class, offered without blocking. A waiting caller only runs its own scope's units.
- Scope state is heap-allocated and reference-counted.
- Each unit runs inside a fresh nested scratch scope.
- At scope end, helpers no thread has claimed are unlinked (the band lists are now doubly linked, for O(1) removal) and their records freed immediately.

## Gate 4: dependencies, groups, outcomes

**Source:** `Runtime.after(class, desc, deps, policy)`, `when_all`, `Dep = OnTask | OnGroup`, `Policy = AllSuccess | AllSettled`, `Exec.input_count` / `input`, `group_open` / `seal` / `counts` / `wait` / `cancel` / `release`, and `Desc.group`.

**Test command:** `strata test tests/jobs_graph.str --both --no-cache --timeout 90`

**Covered:**
- chain and diamond values flowing through `Exec.input`
- AllSuccess downstream of a failure: `PrereqFailed` through two levels, bodies never run, each cleanup exactly once
- AllSettled runs after a failure
- 1,000-way fan-out and 1,000-way fan-in across classes: exactly once, edges all freed
- a 10,000-long chain run in order, then freed from its last handle through the worklist (no recursion)
- edge pool: `TooLarge` when the request could never fit; `Full` one edge short, with no admission, no edge credit leaked and no cleanup; exact fit admitted once the edge comes back
- registration before, during (4 threads × 64) and after the producer publishes, 20 rounds: every successor runs exactly once
- stale, foreign, duplicate and open-group prerequisites refused with no residue
- groups:
  - an empty sealed group settles at once
  - joining after seal → `InvalidGroup`
  - a join refused `Full` is not counted
  - per-outcome counts are correct
  - AllSuccess on a group with a failed member → `PrereqFailed`
  - AllSettled reads the group's totals
- group cycles: depending on one's own (open) group refused; after sealing, nothing can join, so no cycle can form
- cancelling a waiting dependent: `Cancelled`, its AllSuccess successor `PrereqFailed`, one cleanup each
- `group_cancel` with one running member (sees `cancelled()`) and five queued members (cleanup only)
- cancel racing the last prerequisite, 300 rounds: one cleanup and one defined outcome each time
- a group released while open: reused after it settles (`max_groups: 1`, 50 rounds); members never run inline

**Decisions:**
- **Cycles are prevented by construction.** Prerequisites must already be admitted tasks or sealed groups, so no detection pass is needed.
- **Completion grants no ownership.** A dependent reads status, code and value, never the payload; `take` stays with the handle holder.
- **A cancelled group refuses new members**, as does a sealed one.

## Gate 5: owner delivery and shutdown

**Source:**
- `Desc.deliver` / `deliver_ctx` / `owner_cleanup` / `rev_cell` / `revision`
- `Delivery` (`take`); `Runtime.pump(max_items, max_ns)`
- `close`, `is_closed`, `attach_producer` / `detach_producer`
- `drain(timeout_ms)`, `shutdown(timeout_ms, mode)`, `DrainReport`; `destroy` rebuilt on `shutdown`
- owner counters in `Counts`

**Test command:** `strata test tests/jobs_delivery.str --both --no-cache --timeout 90`

**Covered:**
- **Owner affinity:**
  - callback and owner cleanup run on the owner thread; the body runs on a worker
  - `wait` returns without any pump, and nothing is dispatched implicitly
  - another thread's `pump` → `WrongThread`
  - a non-owner `destroy` with owner work outstanding is refused, without closing
  - a task cancelled before claim still gets its cleanup on the owner, and its body never runs
- **Reentrancy:**
  - `pump` / `drain` / `shutdown` / `destroy` from inside a callback are refused (`Reentrant` or false) and leave the runtime open
  - a 51-link chain, where every callback submits the next owner-bound task and waits until it is queued: each pump serves exactly 1 (what was queued at its start), so 51 pumps in all
- **Delivery pressure** (`max_owner_backlog: 4`):
  - the fifth owner-bound task → `Full`, and the caller still owns its context
  - non-owner work is unaffected, and no worker ran a callback
  - `pump(2)` frees two slots, and admission succeeds again
  - a 1 ns time budget serves exactly one entry
  - untaken payloads are dropped exactly once
- **Revision churn**, 20 rounds × 8 revisions, mixed classes, completion order reversed through a parked Low worker:
  - only the newest revision is delivered, and its callback takes the payload (a second take → `Taken`)
  - 7 stale results per round are suppressed
  - stale payloads are dropped once: at settlement for released handles, at release for held ones
- **Shutdown with a blocked input:**
  - a 100 ms deadline returns incomplete with running 1, waiting 3 and the blocker's id among the unresolved
  - handles stay valid; a late submission → `Closed` with ownership kept
  - a repeated drain is still incomplete; after the gate opens, shutdown completes and joins
  - further shutdown and drain calls are no-ops that report complete
- **`CancelPending`:** 10 queued tasks are suppressed with one cleanup each; the running poller sees `cancelled()`; an owner-bound queued task still gets its owner cleanup and delivery
- **Submit racing close**, 10 rounds × 4 attached producers against `close`: accepted == runs == cleanups; each producer's refused submission keeps ownership; attaching after close is refused; shutdown waits for the producers
- **Producer protocol:** an attached producer holds shutdown open (incomplete, `producers == 1`) until it detaches
- **Off-owner calls:** shutdown, drain and destroy on a worker are refused; callbacks submitting during shutdown get `Closed` with ownership kept
- **Resource accounting:** 50 create/run/drain/destroy cycles with groups, AllSuccess on a group, owner delivery and 8 retained untaken payloads, all dropped once at destroy; the leak-checking allocator is balanced

**Decisions:**
- **Owner-bound settles in `pump`.** Publication (and so `wait`, dependents and groups) happens on the worker; settlement waits for the owner. A slow owner therefore never delays dependent CPU work, but it does hold back drain.
- **Cancelled results are still delivered**, with status `Cancelled`, so the owner always learns the fate of what it asked for. Only stale revisions skip the callback.
- **Owner-bound tasks never run inline**, like group members.
- **No implicit pumping anywhere.** Waiting for CPU work never runs owner callbacks; only drain, shutdown and destroy, called by the owner, serve them.

## Gate 6: scheduling policy, metrics, trace

**Source:**
- `Runtime.reprioritize`, `class_metrics` (`ClassMetrics`), `lock_metrics` (`LockMetrics`)
- `trace_read` / `trace_dropped` (`TraceEvent`, `TraceKind`), `Config.trace_capacity`
- every scheduler-lock acquisition goes through `lk`, which tries first and counts contended acquisitions and wait time

**Test command:** `strata test tests/jobs_sched.str --both --no-cache --timeout 90`

**Covered:**
- **Exact claim order.** One Mid worker behind a gate; 40 Urgent, 20 Normal and 6 Background tasks submitted interleaved. The claim sequence read from the trace equals the policy model (8/4/1 credits per round, bands tried Urgent → Normal → Background, empty bands bank nothing), including the credit the gate's own claim consumed. Background is never more than 12 claims away while it has work queued.
- **Eventual service under sustained urgent load.** Eight self-resubmitting Urgent chains (400 tasks), plus 5 Background and 5 Normal tasks queued before them. Every Background claim stays within the 12-claim bound, and more than 300 Urgent claims follow the last older claim, so the older work finished while the flood was still running.
- **Reprioritize before claim:**
  - a queued Background task promoted to Urgent is claimed first
  - a waiting dependent re-banded to Normal is queued as Normal
  - running, published and stale handles refuse
- **Protected capacity.** With Mid and Low parked and their quotas full, a High probe starts and settles. The metrics show Mid and Low `Full` rejections and zero Mid/Low completions.
- **Metric consistency after a mixed workload**, per class:
  - submitted = admitted + rejected
  - completed = succeeded + failed + cancelled + prereq_failed
  - claims by band = completed
  - each max is no more than its total
  - the totals agree with `counts()`
- **Bounded trace.** A ring of 64 entries after 500 tasks:
  - newest-first window, in time order
  - dropped = 2,500 − 64
  - the last event is a Settle
  - a short read returns the newest events
  - off by default: nothing is recorded
- **Lock contention.** 4 producers × 2,000 tiny submissions: acquisitions ≥ 2 per accepted task, contended ≤ acquired, and wait figures consistent. Figures under load are measured in Gate 9's Bench mode.

**Decisions:**
- **Starvation-freedom comes from the weighted round itself.** It bounds the wait in claims, not seconds, so no time-based aging was added. Priority promotion within a class is explicit, through `reprioritize`, and refused once a worker has claimed the task.
- **Trace events are recorded under the scheduler lock**, so they are totally ordered and their timestamps never decrease.
- **One global lock stays for now.** Per-class locks wait for evidence that `mu` is the bottleneck. `lock_metrics` supplies that evidence.

## Gate 7: algorithms and standalone consumers

**Source:**
- `kit/jobs/parallel.str`: `map`, `reduce`, `scan`, `filter`, `AlgoError`, `DEFAULT_PARTITION`
- `Runtime.allocator`, `Runtime.wait_owner_work` (an owner event-loop wait; tested in `jobs_delivery.str`)
- `examples/jobs_basic.str`, `examples/jobs_image_baker.str`

**Test command:** `strata test tests/jobs_parallel.str --both --no-cache --timeout 120`

**Covered:**
- **`map`:** sizes 0, 1, 7, 1,000, 4,097 and 100,003 × budgets 0, 1, 3 and 5 equal the serial loop; a short output is refused
- **`reduce`:**
  - integer sums and a struct accumulator (min, max, count; `A ≠ T`) equal serial, for partitions 1, 5, 4,096 and over n
  - float sums over 100,003 irregular values are bit-identical across 4 budgets × 3 classes at a fixed partition
  - with one partition, the float sum is bit-identical to the serial fold
- **`scan`:**
  - inclusive and exclusive integer prefixes equal serial, for partitions 1, 7 and 4,096
  - exclusive scan in place (output aliasing input) is correct
  - a float scan of 20,011 values is bit-identical across budgets
- **`filter`:** stable for partitions 1, 64 and 4,096; `keep` is called exactly n times; keeping none works; `OutputTooSmall`
- **Errors:** `WorkerOnly` on a disabled lane → `UnsupportedLane`; `WorkerOnly` from another class's worker → `WrongContext`; `CallerSafe` there succeeds
- **`jobs_basic`** prints the expected values, then shuts down complete

**Image baker** (`examples/jobs_image_baker.str`; workers High 1, Mid 2, Low 2; Mid quota 40):

Structure:
- The owner frame loop issues seven 512×256 requests.
- **Low:** each request's input provider (one slow at 60 ms, one failing).
- **Mid:** 32 tiles per request, registered with `after` on the input, reading its immutable parameter table and writing disjoint image regions; then a combine task waiting on the tile group.
- **Owner:** delivery only for the newest request (revision cell).
- **High:** an Urgent probe every frame.

The run, in order:
1. Request 1 is shown.
2. Slow request 2 is overtaken by request 3 and completes late. Its combine is suppressed as stale.
3. Request 4's input fails: its 32 tiles are `PrereqFailed`, never run, and request 3 stays shown.
4. Request 5 is superseded, and its group and input are cancelled.
5. Request 6 is shown and written to `examples/out/jobs/baker_final.ppm` on Low.
6. Request 7 is in flight when `shutdown(CancelPending)` runs.

Every run (12/12 release runs of the final version):

| Check | Result |
|---|---|
| Shown image vs serial bake | byte-identical (CRC `2b6a76e0`) |
| Overtaken / failed / cancelled requests | 1 / 1 / 1 |
| Stale combines suppressed | 2 (requests 2 and 5) |
| Backpressure | hundreds to thousands of `Full` tile admissions, each retried on a later frame without blocking it |
| Class overlap (complete trace, 0 events dropped) | 107 Mid claims while a Low task was running |
| Shutdown under load | complete, 0 unresolved, 0 request buffers left |
| High probes | tens of µs average latency, sub-millisecond maximum, with Mid saturated |

**Feeding policy.** The owner feeds the newest request first, and an older request's tiles only once that request's input has published. The first version fed requests in slot order. Superseded request 2's 32 tiles then sat waiting on its slow input while holding Mid records, starving the newer request (backpressure doing its job). This is guidance for hosts: admit superseded work only when it is runnable.

**Decisions:**
- **Typed kernels (since M323).** The kernels were first non-generic, with callbacks cast to `fn(*u8, *u8, *u8)` over byte strides, because generic functions could not be function values. Strata M323 (generic function values, built 2026-12-13 23:59) removed that limit, and every kernel is now a generic function (`map_k[T, U]`, `fold_k[T, A]`, `scan_k[T]`, `mark_k[T]`, `pack_k[T]`) passed to the runtime's scopes as a value.
  - The function-pointer casts, `copy_bytes` and `sizeof` are gone.
  - `scan` keeps a typed copy of each element, so in-place scans no longer need a scratch buffer.
  - The public API did not change.
- **Reproducible results.** Reduce, scan and filter use fixed partitions (default 4,096) that never depend on the worker count; partials are combined serially in index order. Results are bit-identical across runs, budgets and classes; associative operations equal a serial fold.
- **Filter evaluates once.** It stores one flag byte per element, so `keep` runs exactly once per element. Scan calls `op` twice per element.

## Gate 8: opt-in Strata3D terrain consumer

Full write-up: `Strata3D/docs/jobs/ENGINE_HANDOFF.md`.

**Engine changes:**
- One narrow hook in `engine/src/terrain_sim.str`: `TerrainWorld.par_for` / `par_ctx`, an executor for `build_jobs`, with the pool and serial paths unchanged.
- New files: `engine/src/jobs_terrain.str` (parity adapter, recipe snapshots, `AsyncTerrain`), `tools/src/jobs_terrain_checks.str`, `jobs.ps1` and `docs/jobs/ENGINE_HANDOFF.md`.
- `kit.jobs` gains no engine types.

**Async pipeline:**
1. The owner plans batches: targets plus the neighbours they re-stitch.
2. Mid builds each chunk from a reference-counted deep-copy snapshot.
3. A High completion is delivered in `pump`, under per-frame item and time limits.
4. The owner validates the world revision, each tile's request generation and the post-commit seams, then commits all or nothing; the prior tiles stay visible until then.
5. The frame never waits for workers.

**Checks** (all pass, 3 of 3 runs):
- parity of the 36-chunk region and promoting edit across serial / pool / runtime split / runtime all-Mid
- cold-start async equals the serial `ChunkStreamer`
- the 280 m flight with progress during the flight and a High simulation throughout
- a far result after newer near work, rejected as stale
- 30 seam reversals
- an edit promoting a tile to volume while batches are in flight
- 3 simulated failed publications released and retried
- collision on the async world
- shutdown under load with 6 batches in flight
- zero leaked chunks or snapshots

**Measurements:**

| Measure | Result |
|---|---|
| Region build, all at equal worker count: pool(5) / runtime Mid 5 | 19.3 / 19.1 ms |
| Region build, runtime default split (Mid gets its share) | 27.6 ms |
| 280 m flight, async owner frame (p95 / max) | 0.12 / 0.93 ms |
| 280 m flight, synchronous streamer step (p95 / max) | 1.03 / 15.0 ms |

**Not done, and documented as such:**
- **GPU publication with rollback.** CPU acceptance is separate from GPU publication. The async path is not enabled by default.
- **Session integration.** `TerrainSession` still owns its legacy pool.

## Gate 9: hardening, profiling, documentation

**Runner:** `tests/run_jobs.ps1 -Mode Quick|Full|Bench|Soak`, every step bounded, ending in a pass/fail matrix.

**Hardening program:** `tests/jobs_soak.str` runs seeded trials, a million-job run, and a timed soak.

Each seeded trial uses:
- **a random configuration:** budget 0–6, quotas 8 or 256, an edge pool of 16 or 1,024, an owner backlog of 4 or 256, trace on or off, a shared single worker
- **a random mix of 200–1,200 operations:** spawn (with groups, delivery, revisions, eligibility), `after` on tasks and groups, open, seal and cancel groups, cancel, take, release, reprioritize, revision bumps, `parallel_for`, pump
- **a random shutdown mode** (Finish or CancelPending)

It then checks:
- one cleanup per admitted context and none for refused ones
- no body run twice
- payloads = drops + takes
- balanced per-class metrics
- nothing live after shutdown, and `destroy` true

A failure prints its seed (`trials-from SEED 1` reruns it).

### Pass/fail matrix (final runs, release compiler as in Gate 0, 6 CPUs)

| Run | Result |
|---|---|
| Full: 7 suites × 4 rounds, `--both --no-cache` (28 steps) | 28/28 PASS |
| Full: `jobs_basic`, `jobs_image_baker`, 100 seeded trials, one million jobs | all pass by their own output (`all checks hold`, `failed=0`, `MILLION completed=1000000`)* |
| Soak, 10 minutes: 14,275 seeded trials, plus a million-job round after every 25 | **0 failures** (`SOAK minutes=10 trials=14275 failed=0`)* |
| Bench: image baker ×3, one million jobs ×3 | 6/6 PASS |
| `Strata3D/jobs.ps1 all`: kit Quick (10/10), terrain trial checks, existing terrain suites, bench | OK |

\*The first Full and Soak matrices flagged these rows FAIL. The runner then matched `FAILED` case-insensitively, so the word "failed" in `failed=0` and in the baker's per-class lines tripped it. The matcher is now case-sensitive on the test runner's `... FAILED` marker; the Bench and Quick runs after the fix show these steps PASS.

### Re-verification on the compiler with BUGS.md #250 (strata 1.7.0, built 2026-12-13 23:39)

- **Probes:**
  - `std.iter.Variants` now converts to `Iterator` (#250 shipped).
  - Generic function values (roadmap M323) are still unavailable, so `kit.jobs.parallel` keeps its casts until M323 lands.
- **`tests/run_jobs.ps1 -Mode Full`:** 32/32 PASS. Every suite ×4 in both builds, the examples, 100 seeded trials and one million jobs (1.10 s).
- **`Strata3D/jobs.ps1 all`:** OK. Kit Quick 10/10, all 20 trial checks, the existing terrain suites, `TERRAIN_ROUTE_OK 11/11`, `TERRAIN_SMOKE_OK` and the bench.
  - The first measurement set was noisy (pool region 47 ms; the machine was busy), and the bench set matched earlier runs: pool 16.7 ms, runtime Mid 5 15.3 ms, async flight frame p95 62 µs, synchronous streamer 943 µs.

### Re-verification after M323 (strata 1.7.0, built 2026-12-13 23:59), with `kit.jobs.parallel` on typed kernels

- **Probe:** `body1[i64]` as a `let` and `body2[i64, f32]` passed to a range runner both work.
- **`tests/jobs_parallel.str`:** 6/6 in both builds, including the bit-identical float reduction and scan checks.
- **`tests/run_jobs.ps1 -Mode Full`:** 32/32 PASS (100 seeded trials, failed=0; one million jobs in 0.80 s).
- **`Strata3D/jobs.ps1 all`:** OK (kit Quick 10/10, all 20 trial checks, the terrain suites, route 11/11, smoke, bench).

### Closing the remaining handoff items (2026-12-14, compiler built 23:59)

**Added:**
- **Metrics:** `ClassMetrics.blocked_ns_*` (dependency-blocked time, admitted → ready), `start_delay_ns_*` (submit → start) and `Counts.peak_retained_bytes`.
- **Trace:** `TraceKind.Depend` events carry the prerequisite (`dep`, `dep_gen`, `dep_group`).
- **`parallel.reduce_ranges`:** the fold works over a whole range; its partitions are identical to `reduce`'s.
- **`Config.spin_us`** (default 50): one idle worker per queue, and `wait`, poll briefly before sleeping.
- **Finer automatic grain:** n over threads × 16 ranges.

**Tests:**
- `jobs_sched` adds a metrics and trace test, so 8 tests.
- `jobs_parallel` adds `reduce_ranges` bit-identical to `reduce` for every budget and partition, so 7 tests.

**Docs:** DESIGN.md gains the operation table (allocates, blocks, runs user code) and the ownership-by-outcome table.

**Runner:**
- adds the `std.sync`, `std.chan` and `std.atomic` suites
- runs both examples in both builds
- loses its machine path (`-EnginePath` or `STRATA3D_HOME`, SKIP when absent)
- Bench mode runs `tests/jobs_bench.str`

`Strata3D/jobs.ps1` now runs the full `terrain.ps1` (with `tools/src/checks.str` and the engine's inline tests).

**Results:** Full 37/37 PASS; Bench 8/8 PASS, including the Strata3D bench.

**The debug-build example run found one problem**, in the example, not the runtime:
- The baker's Low/Mid overlap check read the trace, and the slower debug build ran enough frames to overflow the ring.
- The check now counts Mid tiles that start while a Low provider is running, using atomics: 38–50 per run, 5/5 in each build.

#### Benchmark matrix (release, 6 CPUs, `default_workers` 5; every executor alone while measured)

Lists the median and worst cases. The p95, p99 and sample counts are in `tests/jobs_bench.str`'s output.

| Case | Serial | Pool (5) | Runtime, 5 on Mid | Notes |
|---|---|---|---|---|
| Empty dispatch round trip, median / worst | — | 7.9 µs / 8.3 ms | **1.9 µs** / 0.17 ms | before `spin_us`: 66.7 µs (thread wake-up) |
| Empty `parallel_for` of 64, median | — | 6.3 µs | 9.8 µs | one scope record per call |
| 200,000 × 2 µs, even | 470 ms | 136 ms | 94.5 ms (auto) | grain 1: 98 ms; one range per thread: 112 ms |
| 400 × 1 ms, even | 401 ms | 98.8 ms | 93.7 ms | |
| 4,096 items, skewed (the last 1/8 is 21× heavier) | 287 ms | 74.9 ms | **68.6 ms (auto)** | one range per thread: 232 ms; auto at threads × 4 was 82 ms before tuning |
| 50,000 owned × 2 µs (window of 4,096) | 102 ms | 28.6 ms | 54.1 ms | 7 lock acquisitions per task; the measured cost of owned tasks (about 1 µs each) |
| 300 owned × 1 ms | 300 ms | 73.2 ms | 66.2 ms | |
| Reduce over 10 M f64 | 14.5 ms | — | per element 21.1 ms; **`reduce_ranges` 5.0 ms** | bit-identical to each other |
| Fan-out/in, 1 → 1,000 → 1, median | — | — | 3.56 ms | about 3.6 µs per task, end to end |
| Cold create + destroy, median | — | 0.23 ms | 0.69 ms | the runtime allocates its fixed storage and waits for workers |
| First / second task after create, median | — | — | 7.2 / 1.7 µs | |

**Saturated multi-class runtime** (default split High 2 / Mid 2 / Low 1, with Mid and Low flooded by 1 ms Background tasks):

| Measure | Result |
|---|---|
| High probe, idle: median / p99 / worst | 1.3 / 3.4 / 51 µs |
| High probe under saturation: median / p99 / worst | **1.3 / 3.5 / 9.8 µs** |
| The same probe on the legacy pool, one shared queue: p99 / worst | **14.6 / 15.1 ms** (head-of-line blocking behind background work) |
| `shutdown(CancelPending)` with 1,995 tasks live | 1.34 ms |
| Idle destroy | 0.20 ms |

**Memory** (working set):
- 3.07 MB before; 3.83 MB with a default runtime alive (that difference is the fixed capacity).
- Unchanged after 100,000 tasks: live memory is bounded.
- Back to 3.07 MB after destroy.
- Live declared bytes peaked at 64 KiB, now 0.
- Peak process working set: 83.7 MB, dominated by the 10 M-element reduction input.

**Reading the trade-offs:**
- **Scoped loops** match or beat the pool.
- **Owned tasks** cost about twice the pool's per-task overhead, from one lock and 7 acquisitions per task. They are meant for work of about 10 µs and up; fine-grained work should use scopes. Batch submission would be the next lever if that ever matters.
- **Class separation** is the runtime's decisive advantage under load: probe tails of 3.5 µs against 14.6 ms.
- **`reduce` versus serial.** Calling a function per element makes `reduce` slower than an inlined serial loop, so the docs point bulk numeric folds at `reduce_ranges`.

### Engine integration (Strata3D, 2026-12-14)

Details are in `Strata3D/docs/jobs/ENGINE_HANDOFF.md`.

**What was added:**
- **Session hook.** `TerrainSession` gained an executor hook (`exec_step` / `exec_teardown` / `exec_ctx`, null by default).
- **`engine/src/jobs_session.str`.** `enable(&session, Pool | Runtime | Async)` replaces the session pool with one runtime.
- **GPU publication with rollback.** `AsyncTerrain` uploads into fresh slots and swaps only after every upload and the flush succeed; otherwise it releases the fresh slots, keeps the old tiles and retries.
- **Lab flag.** `TerrainLab --exec=pool|runtime|async`.

**Verification** (`./jobs.ps1 all`: OK):
- 24/24 trial checks, including the real-GPU rollback checks
- the full `terrain.ps1` (with `tools/src/checks.str` and the Vulkan allocator test)
- TerrainLab route, blocked route, headless, smoke and flight on all three executors

**Async flight streaming step:** p99 0.52–0.97 ms against 1.38–1.6 ms for the pool. The default stays the pool until the owner decides.

### Totals and measurements

- **100 seeded trials:** 12,679 admitted, 21,322 refused, 10,716 bodies run, 2,452 owner deliveries, 2,762 payloads, 528,526 scope items, all accounted for.
- **One million owned jobs** (one producer, Mid 2 workers, quota 4,096): 888–979 ms (about 1.0–1.13 M jobs/s).
  - A 1,000,000-item `parallel_for`: 64–67 ms.
  - Scheduler lock: about 13–16.5 M acquisitions, 9–19 k contended (≈0.1%).
- **Image baker:** every check holds; High probe latency 3 µs average, under 2 ms worst, with Mid saturated.
- **Against the Gate 0 baseline** (same compiler build):
  - region36 pooled was 14.6–22.4 ms at Gate 0. Now: pool 16.6–19.3 ms, runtime with Mid 5 16.0–19.1 ms, runtime default split 21.8–27.6 ms (Mid's share only).
  - Promoting edit: pool 9.0–10.6 ms against 8.8–10.8 ms at Gate 0.
  - The engine bench's own `BENCH_JOBS` line (region36 pooled 15.9 ms, promoting edit 9.0 ms) is unchanged in kind.
  - Timing is never used as a pass threshold.

### The handoff's API, as built

| Handoff operation | Built as |
|---|---|
| `Runtime.create(allocator, config)` | `Runtime.create(alloc, Config) -> *Runtime ! StartError`; `effective()` |
| `runtime.lane(class)` | A `Class` argument on every submission and scope. A lane carries nothing beyond the runtime and the class, so handles stay plain data, and no lane object can outlive the runtime. |
| `parallel_for` / `parallel_ranges` | the same names, plus `range_plan` |
| `join_with_owner` | `join_with_owner(class, worker, wctx, caller, cctx)` |
| `try_spawn` / `submit_or_run` | the same names (`Submitted = Accepted / RanInline / Rejected`) |
| `after` / `when_all` | `after(class, desc, deps, Policy)`; `when_all` is AllSettled |
| `task.poll` / `take` / `release` | `status`, `wait`, `take`, `release` |
| `group.add` / `seal` / `completion` | `Desc.group`; `group_seal`; `Dep.OnGroup(group)`, `group_wait`, `group_counts` |
| `task.cancel` / `group.cancel` | `cancel`, `group_cancel` |
| `owner.pump(budget)` | `pump(max_items, max_ns)`; `wait_owner_work` |
| `close` / `drain` / `shutdown` | `close`, `drain(timeout)`, `shutdown(timeout, mode)`, `destroy`, `attach_producer` / `detach_producer` |

### Ownership and file list

**Strata checkout:**

| Path | Status |
|---|---|
| `kit/jobs/runtime.str` | new |
| `kit/jobs/parallel.str` | new |
| `kit/jobs/pool.str` | edited: `scratch_release_thread_public` only |
| `kit/jobs/README.md`, `DESIGN.md`, `PROGRESS.md` | README refreshed; the other two new |
| `tests/jobs_runtime.str`, `jobs_scope.str`, `jobs_graph.str`, `jobs_delivery.str`, `jobs_sched.str`, `jobs_parallel.str`, `jobs_soak.str` | new |
| `tests/jobs_pool.str` | unchanged in this task |
| `tests/run_jobs.ps1` | new |
| `examples/jobs_basic.str`, `examples/jobs_image_baker.str` | new |
| `examples/out/jobs/` | generated |

Not touched: std, the compiler, nav, physics, shaders.

**Strata3D:**

| Path | Status |
|---|---|
| `engine/src/terrain_sim.str` | the `par_for` / `par_ctx` hook only |
| `engine/src/jobs_terrain.str`, `tools/src/jobs_terrain_checks.str` | new |
| `jobs.ps1` | new |
| `docs/jobs/ENGINE_HANDOFF.md` | new |
| `docs/STRATA_STD_HANDOFF.md` | compiler-findings addendum |

Not touched: `terrain_session.str`, the Vulkan code, gameplay.

**Backups:** `Strata3D/build/jobs2_backups/` holds `gate0_start` through `gate9_green`, `gate4_start`…`gate8_start` (prior versions of every file changed), and `baker_v1.str`. Nothing was committed or pushed.

### Remaining risks and limitations

- **One scheduler lock.** About 0.1% contended at 1 M tiny jobs/s, so no finer locking was added.
- **Async terrain is CPU acceptance only.** GPU rollback is not built, so it is off by default.
- **No recovery from a panicking body**, and allocation failure in `create` stops the process.
- **`terrain.ps1`'s summary counts 0 on fully cached runs.** It matches `N test(s) passed.` but cached runs print `N test(s) passed (N cached).` This predates this work, and the suites themselves pass.

## Failed seeds and incidents

- **Gate 3, run 9 of a 40-run loop:** `join_with_owner` test, release build. `panic at jobs_scope.str:160` (`filler` refused `Full`).
  - **Cause:** a late helper from earlier joins still held one of Mid's two records, so the test's capacity setup raced the runtime.
  - **Fixes:** (1) the runtime now reclaims unclaimed helpers at scope end, so records come back as soon as the call returns; (2) the test waits for quiescence before building its capacity setup.
  - **Result:** 60/60 loops of that test, then 10/10 full `--both` repeats.
- **Gate 4, review before checkpoint:** two defects found by reading the code, not by a failing run. Both are fixed, each with a regression test.
  - A group released while still open was sealed but never freed when it later settled, so its record leaked: `group_settle` now frees it.
  - `submit_or_run` could run a group member inline, bypassing the group's accounting: group members are now never run inline.
- **Gate 9:**
  - **Runner false failures.** See the matrix note: the runner's case-insensitive `FAILED` match is fixed.
  - **`jobs.ps1` parse error.** `"$Action: OK"` parses as a drive-qualified variable in PowerShell; it is now `${Action}`.
  - **A latent bug in the soak program**, removed before it ran: an unreachable payload branch without a header.
  - **No seed has ever failed.**
- **Gate 8:**
  - **In-flight tiles leaving the window.** Found in review: their request generation did not move, so a late result could still commit (and be evicted a frame later). `plan` now invalidates them, and the far-after-near check proves the rejection.
  - **`high_sim_ran_throughout` threshold.** The first version expected ≥ 200 simulation batches in 280 frames. Simulation results share the owner's per-frame pump limit with terrain commits, so the check now asks for at least one per 3 frames (140 observed).
  - **Uneven parity comparison.** The first timing compared the pool's 5 workers with the runtime's default Mid share. A runtime with all 5 workers on Mid now gives the equal-budget comparison.
- **Gate 7:**
  - The first cross-class algorithm test expected `WrongContext` for a `CallerSafe` call. By design (Gate 3) that applies only to `WorkerOnly`; the test is corrected.
  - `map` and `scan` were first written returning `AlgoError ! void` (value and error swapped). It went unnoticed because a generic body is only checked when instantiated. The tests instantiate every algorithm.
- **Gate 6, first run:**
  - The eventual-service test first sampled the flood counter after `wait` returned. Waking the main thread took long enough that the whole flood had finished, so the sample was meaningless. The test now checks the same property from the trace: Urgent claims follow the last older claim.
  - In review, the disabled trace was found allocating a 1-entry buffer that `release_storage` never freed. Fixed before the first run.
- **Gate 5, first run:**
  - `destroy` called off the owner thread set `closed` before deciding to refuse, so a refused destroy left the runtime closed. It now refuses before touching anything.
  - A test callback checked for a second `take` before freeing the first payload. The test is fixed.
- **Gate 4, test design:** the first edge-capacity test asked for 10 edges from a pool of 9. The runtime correctly answered `TooLarge`, not `Full`. The test now covers both cases.
