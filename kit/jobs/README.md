# `kit.jobs`: a three-class job runtime, data-parallel algorithms, a standalone pool, and per-thread scratch

| Module | What it is for |
|---|---|
| `kit.jobs.runtime` | **The runtime.** Three execution classes (High, Mid, Low) with their own workers and queues: owned tasks, dependencies, groups, cancellation, owner-thread delivery, bounded admission, shutdown, metrics, trace, and borrowed scoped work. |
| `kit.jobs.parallel` | Typed `map`, `reduce`, `scan`, `filter` on a runtime class, reproducible across worker counts. |
| `kit.jobs.pool` | The original standalone `Pool` (no runtime needed) and the thread-local `Scratch` arenas both use. |

Pure Strata on `std.sync`, `std.atomic` and `std.chan`. Design: [DESIGN.md](DESIGN.md). Status and evidence: [PROGRESS.md](PROGRESS.md). A one-page tour: `examples/jobs_basic.str`. A full pipeline: `examples/jobs_image_baker.str`.

## Quick start

```
use kit.jobs.runtime as rtm

let rt = rtm.Runtime.create(&mem.heap, rtm.Config {}) catch { ... }   // the creating thread is the owner
defer _ = rt.destroy()

// borrowed, synchronous: body(lo, hi, ctx) over disjoint ranges; the caller helps
_ = rt.parallel_ranges(rtm.Class.High, n, body, (&ctx) as *u8, rtm.ScopeOpts {})

// owned: never blocks, never runs your code inline; a rejection leaves you owning ctx
let t = rt.try_spawn(rtm.Class.Mid, rtm.Desc { run: job, ctx: c as *u8, cleanup: free_c }) catch |why| { ... }
_ = rt.wait(t)
let out = rt.take(t) catch { ... }   // once; moves any payload to you
_ = rt.release(t)

// a dependent that never occupies a worker while it waits
let deps = [rtm.Dep.OnTask(a), rtm.Dep.OnTask(b)]
let s = rt.after(rtm.Class.High, rtm.Desc { run: combine }, deps[0..2], rtm.Policy.AllSuccess) catch { ... }

// results delivered on the owner thread, inside pump, within item and time budgets
rt.try_spawn(rtm.Class.Low, rtm.Desc { run: load, deliver: on_loaded, deliver_ctx: me })
loop { _ = rt.wait_owner_work(16); _ = rt.pump(32, 2000000) ... }
```

## Classes, budget and urgency

- **One aggregate worker budget** (`Config.budget`, default: cores − 1), split one per class and then extras to Mid, High, Mid, …
  - Budget 2 is High + Mid, with Low disabled. Budget 1 is High only.
  - Classes can be aliased (`alias_low_to_mid`) or share one worker (`shared_single_worker`), only when asked.
  - Per-class `workers`, `max_tasks` (record quota) and `os_priority` can be set; `effective()` reports what was applied.
- **Separate everything.** Each class has its own workers, queue and record quota; there is no cross-class stealing. A full Low class cannot block High admission.
- **Urgency within a class.** Urgent, Normal and Background bands are claimed in weighted rounds (default 8/4/1). Background is never more than 12 claims away while it has work. `reprioritize` moves a task before it is claimed.

## Owned tasks and their lifecycle

- **States.** A task is admitted, then waits, is ready, runs, is cleaned, is published, and settles.
  - The capture `cleanup` runs exactly once, before publication. It also runs when a task is cancelled before it starts, or when its prerequisites failed under AllSuccess.
- **Outcomes.** A body returns 0 (Succeeded), `CANCELLED` (Cancelled) or any other code (Failed). A result is a value word plus an optional payload. `take` moves it out once; an untaken payload is dropped once, when the task is released or the runtime destroyed.
- **Handles** are `{runtime, index, generation}`. Stale, foreign and already-taken uses get explicit errors, never another task's data.
- **Admission is bounded.** Rejections are `Full`, `TooLarge`, `Closed`, `UnsupportedLane`, `InvalidDependency`, `BudgetExceeded` and `InvalidGroup`, always with the caller keeping ownership.
  - `submit_or_run` adds an explicit inline fallback, only for caller-safe work refused `Full`. It never inlines group members or owner-bound tasks.
- **Bulk submission:** `try_spawn` never blocks. A producer that may outrun the workers keeps a window of handles, and on `Full` waits for its oldest task rather than retrying (see `submit_windowed` in `tests/jobs_bench.str`).
- **Idle wake-up:** `Config.spin_us` (default 50 µs) lets one idle worker per class, and `wait`, poll briefly before sleeping. That cuts a dispatch round trip from about 67 µs to 2 µs on Windows. Set it to 0 to never spin.
- **Cancellation is cooperative.** `cancel` suppresses a task that has not started; a running body polls `Exec.cancelled()`.

## Graphs and groups

- **Dependencies.** `after(class, desc, deps, policy)` and `when_all` take any mix of tasks and *sealed* groups.
  - Under `AllSuccess`, an unsuccessful input makes the dependent `PrereqFailed`: cleanup only, no body.
  - Under `AllSettled`, the body runs and reads every input through `Exec.input`.
  - Completion grants no payload ownership.
- **Groups.** `group_open`, join through `Desc.group`, then `group_seal` / `group_wait` / `group_counts` / `group_cancel` / `group_release`. An empty sealed group completes at once.
- **Cycles cannot form.** Only sealed groups can be depended on, and nothing joins a sealed group.
- **Admission is all-or-nothing.** Edges come from a fixed pool (`max_edges`) and are reserved together with the record. Long chains free iteratively.

## Owner delivery and shutdown

- **Owner-bound tasks.** With `deliver` (and optionally `owner_cleanup`), a task reserves an owner slot at admission (`max_owner_backlog`). It publishes on a worker, then is served in FIFO order by `pump`, only on the owner thread.
  - One pump never serves more than was queued when it began.
  - A `rev_cell` / `revision` pair suppresses stale results; their payloads are still dropped exactly once.
- **Nothing pumps implicitly.** `wait` returns at publication. `wait_owner_work` blocks an owner loop until something arrives.
- **Shutdown phases:**
  1. `close`
  2. drain, serving owner delivery
  3. `attach_producer` / `detach_producer` for external threads
  4. join the workers
  5. free

  `drain` and `shutdown` take deadlines. On timeout they return a `DrainReport` with unresolved task handles and keep everything alive. `shutdown(CancelPending)` suppresses work not yet started. `destroy` does it all without a deadline.

## Borrowed scoped work

`parallel_for`, `parallel_ranges` and `join_with_owner` are synchronous. They borrow the caller's data only for the call.
- Helpers are offered without blocking, and the caller always works.
- Each unit runs in a fresh scratch scope.
- Nested scopes of the same class make progress with every worker busy.
- `WorkerOnly` scopes refuse rather than hang: `UnsupportedLane`, `WrongContext` across classes, or `Full`.

## Algorithms (`kit.jobs.parallel`)

- **The functions.** `map[T, U]`, `reduce[T, A]`, `scan[T]` (inclusive or exclusive, in place allowed) and `filter[T]` (stable; `keep` runs once per element).
- **`reduce_ranges[A]`** takes a fold written over a whole range (`fold(&acc, lo, hi, ctx)`). It uses the same partitions as `reduce`, with no call per element. Prefer it for bulk numeric folds: 10 M f64 take 5 ms against 21 ms for `reduce` and 14.5 ms serial.
- **Typed throughout.** Each algorithm passes a generic kernel instantiated for its element types to a runtime scope as a function value; no casts are involved.
- **Reproducible results.** Reduce, scan and filter use fixed partitions (default 4,096 elements) that never depend on the worker count, and combine partials in index order. Results are bit-identical across runs, budgets and classes. Associative operations equal the serial fold; floats may differ from it in the last bits unless `partition >= n`.

## Metrics and trace

- `counts()` gives runtime totals.
- `class_metrics()` gives per-class submissions, rejections by reason, outcomes, claims by band, queue-wait and run times, and peaks.
- `lock_metrics()` gives scheduler-lock acquisitions, contended acquisitions and wait time.
- `Config.trace_capacity > 0` records a bounded, totally ordered event ring (`trace_read`, `trace_dropped`).

## The standalone `Pool` (`kit.jobs.pool`)

```
use kit.jobs.pool as jobs

let pool = jobs.Pool.new(&mem.heap, jobs.default_workers()) // one per core, minus one
defer pool.destroy()
jobs.parallel_for(pool, n, body, (&ctx) as *u8)             // body(i, ctx) for every i in 0..n
```

- **Pools stay put.** `Pool.new` / `Pool.new_with_queue(alloc, workers, queue_cap)` place the pool on the heap and return a pointer. `destroy` runs queued jobs, joins and frees. A pool with 0 workers runs everything on the calling thread.
- **`parallel_for` never blocks on the queue.** Helpers are offered with a non-blocking send, and the caller runs what could not be queued. Nested and simultaneous calls make progress with every worker busy and the queue full.
- **Two kinds of submission.**
  - `submit` from outside the pool blocks while the queue is full.
  - `submit` from one of the pool's workers never blocks: it runs the job inline when the queue is full.
- **Two kinds of waiting.** `group.wait()` blocks; use it outside the pool. Inside a job, use `pool.wait(&group)`, which runs queued jobs while waiting.
- **When to use which.** A runtime does not create pools behind its own workers. Use the Pool for a simple fixed set of workers with no classes; use the runtime for anything with priorities, ownership, graphs or an owner thread.

## Scratch memory

`var sc = jobs.scratch_begin()` opens a scope on the calling thread's own arena, and `sc.end()` gives back everything allocated in it. `&sc` is a `mem.Allocator`.
- **Never shared between threads.** Nested scopes keep outer memory (they end last-in, first-out).
- **Misuse stops the program** with a message: using a scope from another thread, allocating from an outer scope while an inner one is open, or ending scopes out of order.
- **Bounded.** A thread's blocks return to the heap when its outermost scope ends, and a worker's when it exits.
- **Every runtime body runs inside a fresh scope.**

*`worker_slot(pool)` / `slot_count` are retired. Every non-worker thread got the same slot, and nested work ran on its parent's slot, so slot-indexed scratch could be corrupted by design. Use `Scratch`.*

## Migrating from `Pool` to the runtime

| Pool | Runtime |
|---|---|
| `Pool.new(alloc, n)` | `Runtime.create(alloc, Config { budget: n })`; pick a class per workload |
| `parallel_for(pool, n, body, ctx)` | `rt.parallel_for(class, n, body, ctx, ScopeOpts {})` |
| `pool.submit(job, ctx)` + `WaitGroup` | `try_spawn` + `wait`, or a group (`group_open` … `group_wait`) |
| blocking `submit` when full | `try_spawn` returns `Full`; retry later, or `submit_or_run` for caller-safe work |
| `pool.wait(&group)` inside a job | express the dependency with `after` (no worker waits), or use a scope |
| `TerrainWorld.pool` | `TerrainWorld.par_for` / `par_ctx` (see Strata3D `engine/src/jobs_terrain.str`) |

## Tests and runner

`powershell -File tests/run_jobs.ps1 -Mode Quick|Full|Bench|Soak` runs the suites in both builds, uncached, with:
- the examples
- seeded randomized trials (`tests/jobs_soak.str`, which prints the seed of any failure)
- one million jobs
- a timed soak (`-Minutes`)

It ends with a pass/fail matrix. The suites are:

| Suite | Covers |
|---|---|
| `tests/jobs_pool.str` | the standalone pool, scratch, Codex regressions |
| `tests/jobs_runtime.str` | budget split, profiles, startup unwind, handles, admission, cancellation, isolation |
| `tests/jobs_scope.str` | scoped ranges, nesting, joins, eligibility, scratch safety |
| `tests/jobs_graph.str` | dependencies, groups, registration races, graph pressure, cycles, cancellation |
| `tests/jobs_delivery.str` | owner affinity, reentrancy, backpressure, revisions, shutdown, producers |
| `tests/jobs_sched.str` | claim order, eventual service, reprioritization, protected capacity, metrics, trace |
| `tests/jobs_parallel.str` | the algorithms against serial references, and reproducibility |

## Limitations

- **One scheduler lock.** It was measured at about 0.1% of acquisitions contended in the million-job run. Per-class locks wait for evidence that they are needed.
- **No preemption.** Urgency orders claims; it never interrupts a running body.
- **A panic in a body stops the process.** The toolchain has no recovery, so the runtime claims none.
- **Allocation failure in `create` stops the process.** Only worker-spawn failure is recoverable (and tested).
- **OS priorities** are requested through `SetThreadPriority` and reported as applied or not. They are advisory.
- **No type-checked capture uniqueness.** Strata cannot express it, so ownership follows explicit transfer rules (the runtime owns `ctx` from acceptance to `cleanup`), with generation-checked handles.
