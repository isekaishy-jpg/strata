# `kit.jobs`: job runtime, parallel algorithms, thread pool and scratch memory

Reference for Strata `v1.10.5`: what the kit holds and what it expects of its caller. For signatures and edge cases, read the modules in [this folder](.), or run `strata doc` on one (`strata doc kit/jobs/parallel.str`).

| Module | What it is for |
|---|---|
| `kit.jobs.runtime` | The runtime: three execution classes (High, Mid, Low), each with its own workers and queue; owned tasks, dependencies, groups, cancellation, owner-thread delivery, bounded admission, shutdown, metrics, trace, and borrowed scoped work. |
| `kit.jobs.parallel` | Typed `map`, `reduce`, `reduce_ranges`, `scan` and `filter` on a runtime class, reproducible across worker counts. |
| `kit.jobs.pool` | A standalone `Pool` that needs no runtime, and the per-thread `Scratch` arenas both use. |

A short tour is `examples/jobs_basic.str`; a whole pipeline is `examples/jobs_image_baker.str`.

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

## Classes, urgency and OS priority

These are three independent settings:
- **Class** (High, Mid, Low): which worker set may run the task. Each class has its own ready queue, condition variable and workers. There is no cross-class stealing.
- **Urgency** (Urgent, Normal, Background): the order among ready tasks inside one class.
- **OS priority:** an optional per-class worker setting. The default is normal, and any setting that cannot be applied is reported.

Separate worker sets protect worker *availability*. CPU time, caches and memory bandwidth are still shared.

### Worker budget

- `Config.budget` (-1 means logical CPUs - 1) or explicit per-class counts. The calling thread is not counted.
- With an automatic split and budget ≥ 3: one worker per class, then extras in a repeating Mid, High, Mid pattern.
  - 3: H1 M1 L1
  - 4: H1 M2 L1
  - 5: H2 M2 L1
  - 6: H2 M3 L1
- Budget 2: High 1, Mid 1, Low disabled. The host may alias Low onto Mid explicitly.
- Budget 1: High only, unless `shared_single_worker` is set. That explicit degraded policy routes all three classes to one shared worker and gives up isolation.
- Budget 0: no workers. Synchronous borrowed work runs serially on the caller. Every asynchronous submission is refused with `UnsupportedLane`; an accepted handle with no thread able to complete it is never returned.
- Startup is staged: either every worker starts, or all started workers are stopped and joined, all storage is freed, and `create` returns `StartupFailed`.

## Scheduling, metrics and trace

- **Claim policy.** Each class keeps one FIFO band per urgency, with credits `weights` (default 8/4/1) per round. A claim takes the first band, in the order Urgent, Normal, Background, that has both work and credit. When no non-empty band has credit, all credits reset. Empty bands bank nothing.
  - So while Background has work, at most `weights[0] + weights[1]` (12) other claims precede it.
  - A class's band order is exactly reproducible from the trace (`kit/tests/jobs_sched.str` checks it against a model).
- **Reprioritization.** `reprioritize(task, urgency)` moves a READY task to the back of its new band, or re-bands a WAITING task. It refuses once the task has been claimed.
- **Metrics.** `class_metrics()` reports per class:
  - submissions, admissions and rejections by reason
  - outcomes, and claims by band
  - ready→claim wait and claim→publish run time (total and maximum)
  - peak queue depth and peak records

  `lock_metrics()` counts scheduler-lock acquisitions, contended acquisitions and wait time.
- **Trace.** With `trace_capacity > 0`, a fixed ring records Admit, Ready, Claim, Publish, Settle, Reject, Cancel, Deliver, Stale and Reprioritize events: time, class, band, record, generation and thread. The oldest entries are overwritten and counted as dropped. Events are written under the lock, so the ring is totally ordered.

`counts()` gives the runtime's totals; `trace_read` and `trace_dropped` read the ring.

## Owned tasks

```
admitted ─▶ waiting (pending > 0) ─▶ ready ─▶ claimed/running ─▶ cleaned ─▶ published ─▶ settled
            └──── cancelled before claim, or prerequisite failed (all-success) ─▶ cleanup only ─▶ published ─▶ settled
```

- **Cleaned:** the capture cleanup has run, outside the lock, on a worker (or on the owner for owner-only captures).
- **Published:** the outcome is immutable and readable through `status` and `take`. Publication happens before dependents are activated.
- **Settled:** publication is done, dependents have been notified, group accounting is done, and owner delivery (if any) has completed. Drain counts settled tasks. For tasks that are not owner-bound, settlement follows publication immediately on the worker. For owner-bound tasks it happens in `pump`.
- **Freed:** the record returns to its class's free list only once it is settled, every handle is released, and no successor still references it.

Each race is decided at exactly one point, under the scheduler lock:
- **Cancel vs claim:** whichever takes the lock first.
- **Cancel vs completion:** the body's returned status wins once the body has started. A cancel request then only sets the flag the body may poll.
- **Last prerequisite vs registration:** registration counts already-settled prerequisites before the successor becomes runnable.

- **Outcomes.** A body returns 0 (Succeeded), `CANCELLED` (Cancelled) or any other code (Failed). A result is a value word plus an optional payload. `take` moves it out once; an untaken payload is dropped once, when the task is released or the runtime destroyed.
- **Handles** are `{runtime, index, generation}`. Stale, foreign and already-taken uses get explicit errors, never another task's data.
- **Bulk submission:** `try_spawn` never blocks. A producer that may outrun the workers keeps a window of handles, and on `Full` waits for its oldest task rather than retrying (see `submit_windowed` in `kit/tests/jobs_bench.str`).
- **Idle wake-up:** `Config.spin_us` (default 50 µs) lets one idle worker per class, and `wait`, poll briefly before sleeping. That cuts a dispatch round trip from about 67 µs to 2 µs on Windows. Set it to 0 to never spin.
- **Cancellation is cooperative.** `cancel` suppresses a task that has not started; a running body polls `Exec.cancelled()`.

Every record, edge, group and owner slot is allocated once, by `create`, so admission never allocates and addresses never move. One scheduler lock guards all bookkeeping; bodies, cleanups, payload drops and owner callbacks always run with it released.

## Graphs and groups

- **Dependencies.** `after(class, desc, deps, policy)` and `when_all` take any mix of tasks and *sealed* groups.
  - Under `AllSuccess`, an unsuccessful input makes the dependent `PrereqFailed`: cleanup only, no body.
  - Under `AllSettled`, the body runs and reads every input through `Exec.input`.
  - Completion grants no payload ownership.
- **Groups.** `group_open`, join through `Desc.group`, then `group_seal` / `group_wait` / `group_counts` / `group_cancel` / `group_release`. An empty sealed group completes at once.
- **Cycles cannot form.** Only sealed groups can be depended on, and nothing joins a sealed group.
- **Admission is all-or-nothing.** Edges come from a fixed pool (`max_edges`) and are reserved together with the record. Long chains free iteratively.

An edge may only come from an already-admitted task or a **sealed** group. A sealed group cannot gain members, so a task can never depend, directly or through a group, on a group it belongs to. Group-based cycles are therefore impossible by construction, rather than detected. Task-to-task edges always point from older to newer records, so they cannot form cycles.

## Owner delivery

The owner is the thread that called `Runtime.create`. An owner-bound task follows these steps:
1. **Publish on a worker.** The outcome becomes immutable, `wait` returns, dependents and group accounting are released, and the record is pushed onto the owner ring.
2. **`pump` on the owner** (FIFO):
   - The revision check: if `rev_cell.*` differs from the task's `revision`, the result is **stale** and its callback is skipped.
   - Otherwise `deliver(deliver_ctx, &Delivery)` runs, with no lock held. It may `Delivery.take` the payload once.
   - Then the owner-side capture cleanup runs, if `owner_cleanup` is set.
   - Only then is the task **settled**. A stale or untaken payload follows the normal path: it is dropped once, when the record is freed.
3. **Bounds and refusals.**
   - One pump serves at most `max_items` entries, and never more than were queued when it began. A callback that submits more owner-bound work therefore cannot extend the current pump.
   - The time budget is checked between entries; the first entry is always served.
   - `pump` off the owner thread is `WrongThread`. A pump inside a callback is `Reentrant`, and so are drain, shutdown and destroy.
4. **Nothing pumps implicitly.** `wait` does not need the owner. `drain`, `shutdown` and `destroy` pump only when the owner itself calls them, because they wait for settlement.

The capture cleanup of an owner-bound task with `owner_cleanup` runs on the owner even when the task was cancelled or its prerequisites failed. Owner-bound tasks are never run inline by `submit_or_run`.

CPU readiness is not host completion. Upload, presentation and GPU-buffer retirement stay with the host, and the host acknowledges them, not the runtime. A timeout never stands in for a fence.

## Shutdown

Phases, each under the caller's deadline:
1. `close`: further admissions are rejected `Closed`, and the caller keeps ownership.
2. `CancelPending` mode only: every task that has not started is suppressed (cleanup only), but for the helpers of a scoped call, which waits for what they do. Running bodies see `cancelled()`.
3. Drain: wait until every admitted task has settled, serving owner delivery when called on the owner.
4. Wait until attached producers have detached.
5. Join the workers.

On the deadline, `shutdown` returns a `DrainReport` and keeps everything alive (workers, records, handles), so it can be called again. The report has counts by state, the number of attached producers, and up to 16 unresolved task handles. `drain` is the same barrier without closing, and can be repeated. `destroy` shuts down without a deadline, then drops untaken payloads and frees storage.

All three are refused on a worker of the runtime and inside an owner callback. `destroy` off the owner thread is refused, without closing, while owner-bound work is outstanding.

**Producer lifetime protocol.** A thread other than the owner that will call into the runtime first calls `attach_producer` (false once closed), and calls `detach_producer` as its last use of the runtime pointer. Shutdown completes, and `destroy` frees, only after every producer has detached. This is the only safe way for an external thread to race `destroy`. Without it, the caller must join its producers before destroying.

## Rejections

`try_spawn` never runs user code. It returns a handle, or a `Rejected` reason with the caller still owning the context and payload:
- `Full`: this class's records, edges or owner slots are currently taken.
- `TooLarge`: the request exceeds a configured ceiling, so retrying cannot help.
- `Closed`
- `UnsupportedLane`
- `InvalidDependency`: stale, foreign or duplicate prerequisites, or an open group.
- `BudgetExceeded`: retained bytes.
- `InvalidGroup`: `Desc.group` is stale, sealed or cancelled.
- Owner-bound tasks: `Full` when every owner slot is reserved; `TooLarge` when `max_owner_backlog` is 0.

A dependent (`after` / `when_all`) reserves its record and one edge per prerequisite in a single step under the lock, so a rejection leaves nothing registered. More prerequisites than the whole edge pool is `TooLarge`; fewer free edges than needed right now is `Full`.

`submit_or_run` runs a ready, caller-eligible job inline only when the class is `Full`, through the same cleanup path. A group member is never run inline, because the group must count its completion.

## What each operation may do

"Lock" means the scheduler lock, held briefly for bookkeeping and never across user code. "User code" means bodies, capture cleanups, payload drops and owner callbacks.

| Operation | Allocates | Blocks | Runs user code on the calling thread |
|---|---|---|---|
| `Runtime.create` | all fixed storage: records, edges, groups, owner ring, trace; and the threads | until every worker reaches its loop | no |
| `try_spawn`, `after`, `when_all` | no | lock only; never waits for capacity (`Full` instead) | no |
| `submit_or_run` | no | lock only | **yes**, only when it returns `RanInline` (body, then cleanup) |
| `status`, `take`, `cancel`, `reprioritize`, `counts`, `class_metrics`, `lock_metrics`, `trace_read` | no | lock only | no |
| `release` | no | lock only | **may**: drops an untaken payload when it frees the record |
| `wait`, `group_wait` | no | **until publication** or settlement; refused on its own workers | no |
| `group_open` / `seal` / `cancel` / `release` | no | lock only | no |
| `pump` (owner only) | no | lock only, plus the user code it runs | **yes**: delivery callbacks, owner cleanups, payload drops |
| `wait_owner_work` | no | up to its timeout | no |
| `drain`, `shutdown` | no | **up to the deadline**; `shutdown` also joins the workers once complete | **yes on the owner**: serves owner delivery while waiting |
| `destroy` | frees everything | until everything settles, without a deadline | **yes**: owner delivery, and drops of untaken payloads |
| `parallel_for`, `parallel_ranges`, `join_with_owner` | **one** scope record per call (none per item) | until every unit finishes | **yes**: units run on the caller (`CallerSafe`, or the class's own worker) and on workers |
| `parallel.map` | one scope record | until done | yes, as above |
| `parallel.reduce` / `scan` / `filter` | one partials array (`filter`: also one flag byte per element), from the runtime's allocator | until done | yes, as above |
| `attach_producer`, `detach_producer`, `close` | no | lock only | no |

Where user code runs:
- **Bodies and ordinary capture cleanups:** on a worker of the task's class.
- **Owner callbacks and `owner_cleanup` captures:** on the owner, in `pump`.
- **Payload drops:** on whichever thread frees the record. That is the worker at settlement (no handle and nothing reading it), the thread calling `release`, the owner in `pump`, or `destroy`.

## Cleanup by outcome

"ctx" is the capture handed in `Desc.ctx`, "cleanup" its `Desc.cleanup`, and "payload" a result set with `Exec.set_payload`.

| Outcome | Body ran | `cleanup` | Payload | What the caller sees |
|---|---|---|---|---|
| **Rejected** (any `Reject`) | no | **not called**: the caller still owns ctx | none | an `err(Reject)`, and no handle |
| **Ran inline** (`submit_or_run` → `RanInline`) | yes, on the caller | once, on the caller | moved to the caller in the returned `Outcome` | no handle |
| **Succeeded** (body returned 0) | yes | once, before publication: on a worker, or on the owner in `pump` with `owner_cleanup` | the runtime holds it until `take` (handle) or `Delivery.take` (callback); otherwise dropped once when the record is freed | `Succeeded`, with value and payload |
| **Failed** (any other code) | yes | once, as above | as above, if one was set | `Failed` and the code |
| **Cancelled by the body** (returned `CANCELLED`) | yes | once | as above | `Cancelled` |
| **Suppressed before start** (`cancel`, `group_cancel`, `shutdown(CancelPending)`) | **no** | once, on a worker, or on the owner with `owner_cleanup` | none | `Cancelled` |
| **Prerequisite failed** (AllSuccess) | **no** | once, as above | none | `PrereqFailed` |
| **Stale at delivery** (revision moved on) | yes | once (an owner cleanup still runs) | dropped once when the record is freed, unless a handle holder takes it | the callback is skipped |
| **Deadline expired** (`drain` / `shutdown` timeout) | (unchanged) | (unchanged) | (unchanged) | a `DrainReport` with `complete = false`; everything stays alive and valid; call again |
| **`destroy`** | everything has settled first | every admitted ctx cleaned exactly once | untaken payloads dropped once | — |

The seeded trials (`kit/tests/jobs_soak.str`) check the first eight rows on every run:
- exactly one cleanup per admitted ctx, and none per refused one
- no body run twice
- payloads = drops + takes

## Borrowed scoped work

`parallel_for`, `parallel_ranges` and `join_with_owner` are synchronous. They borrow the caller's data only for the call.
- Helpers are offered without blocking, and the caller always works.
- Each unit runs in a fresh scratch scope.
- Nested scopes of the same class make progress with every worker busy.
- `WorkerOnly` scopes refuse rather than hang: `UnsupportedLane`, `WrongContext` across classes, or `Full`.
- A grain or a partition may be any positive size: one larger than the work is one range.

## Algorithms (`kit.jobs.parallel`)

- **The functions.** `map[T, U]`, `reduce[T, A]`, `scan[T]` (inclusive or exclusive, in place allowed) and `filter[T]` (stable; `keep` runs once per element).
- **`reduce_ranges[A]`** takes a fold written over a whole range (`fold(&acc, lo, hi, ctx)`). It uses the same partitions as `reduce`, with no call per element. Prefer it for bulk numeric folds: 10 M f64 take 5 ms against 21 ms for `reduce` and 14.5 ms serial.
- **Typed throughout.** Each algorithm passes a generic kernel instantiated for its element types to a runtime scope as a function value; no casts are involved.
- **Reproducible results.** Reduce, scan and filter use fixed partitions (default 4,096 elements) that never depend on the worker count, and combine partials in index order. Results are bit-identical across runs, budgets and classes. Associative operations equal the serial fold; floats may differ from it in the last bits unless `partition >= n`.

## The standalone `Pool` (`kit.jobs.pool`)

```
use kit.jobs.pool as jobs

let pool = jobs.Pool.new(&mem.heap, jobs.default_workers()) // one per core, minus one
defer pool.destroy()
jobs.parallel_for(pool, n, body, (&ctx) as *u8)             // body(i, ctx) for every i in 0..n
pool.each(n, body, (&ctx) as *u8)                           // the same, for kits that take an interface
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

## From `Pool` to the runtime

| Pool | Runtime |
|---|---|
| `Pool.new(alloc, n)` | `Runtime.create(alloc, Config { budget: n })`; pick a class per workload |
| `parallel_for(pool, n, body, ctx)` | `rt.parallel_for(class, n, body, ctx, ScopeOpts {})` |
| `pool.submit(job, ctx)` + `WaitGroup` | `try_spawn` + `wait`, or a group (`group_open` … `group_wait`) |
| blocking `submit` when full | `try_spawn` returns `Full`; retry later, or `submit_or_run` for caller-safe work |
| `pool.wait(&group)` inside a job | express the dependency with `after` (no worker waits), or use a scope |

## Tests

`powershell -File tests/run_jobs.ps1 -Mode Quick|Full|Bench|Soak` runs the suites in both builds, uncached, with:
- the examples
- seeded randomized trials (`kit/tests/jobs_soak.str`, which prints the seed of any failure)
- one million jobs
- a timed soak (`-Minutes`)

It ends with a pass/fail matrix. The suites are:

| Suite | Covers |
|---|---|
| `kit/tests/jobs_pool.str` | the standalone pool and scratch |
| `kit/tests/jobs_runtime.str` | budget split, profiles, startup unwind, handles, admission, cancellation, isolation |
| `kit/tests/jobs_scope.str` | scoped ranges, nesting, joins, eligibility, scratch safety |
| `kit/tests/jobs_graph.str` | dependencies, groups, registration races, graph pressure, cycles, cancellation |
| `kit/tests/jobs_delivery.str` | owner affinity, reentrancy, backpressure, revisions, shutdown, producers |
| `kit/tests/jobs_sched.str` | claim order, eventual service, reprioritization, protected capacity, metrics, trace |
| `kit/tests/jobs_parallel.str` | the algorithms against serial references, and reproducibility |

## Limits

- **One scheduler lock.** `lock_metrics()` says how contended it is.
- **No preemption.** Urgency orders claims; it never interrupts a running body.
- **A panic in a body stops the process.** The toolchain has no recovery, so the runtime claims none.
- **Allocation failure in `create` stops the process.** Only worker-spawn failure is recoverable (and tested).
- **OS priorities** are requested through `SetThreadPriority` and reported as applied or not. They are advisory.
- **No type-checked capture uniqueness.** Strata cannot express it, so ownership follows explicit transfer rules (the runtime owns `ctx` from acceptance to `cleanup`), with generation-checked handles.
