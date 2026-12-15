# kit.jobs Runtime (Jobs 2): design

This is a living document; each gate updates it. Inputs:
- the Jobs 2 handoff (`OPUS_STRATA_JOBS_2.md`)
- Solworker's `docs/cpu-architecture.md` and `docs/evidence-driven-contracts.md` (read-only reference)
- the existing `kit.jobs.pool`

## Modules and boundary

| Module | Contents |
|---|---|
| `kit.jobs.pool` | The small standalone pool (unchanged contract) and per-thread `Scratch`. Usable without a runtime. |
| `kit.jobs.runtime` | `Runtime`, `Config`, lanes, owned tasks, groups, dependencies, cancellation, owner delivery, shutdown, metrics, trace, and borrowed scoped work (`parallel_for`, `parallel_ranges`, `join_with_owner`). These share one scheduler state, so they live in one module. |
| `kit.jobs.parallel` | Algorithms built on runtime scopes: map into preallocated output, fixed-partition reduction, prefix scan, stable filter. |

No engine concepts (frames, entities, rendering, terrain) appear in the kit. A runtime does not create legacy pools; it owns exactly the workers its configuration reports.

## Classes, urgency, OS priority

These are three independent settings:
- **Class** (High, Mid, Low): which worker set may run the task. Each class has its own ready queue, condition variable and workers. There is no cross-class stealing.
- **Urgency** (Urgent, Normal, Background): the order among ready tasks inside one class.
- **OS priority:** an optional per-class worker setting. The default is normal, and any setting that cannot be applied is reported.

Separate worker sets protect worker *availability*. CPU time, caches and memory bandwidth are still shared.

### Worker budget (Gate 1)

- `Config.budget` (-1 means logical CPUs - 1) or explicit per-class counts. The calling thread is not counted.
- With an automatic split and budget ≥ 3: one worker per class, then extras in a repeating Mid, High, Mid pattern.
  - 3: H1 M1 L1
  - 4: H1 M2 L1
  - 5: H2 M2 L1
  - 6: H2 M3 L1
- Budget 2: High 1, Mid 1, Low disabled. The host may alias Low onto Mid explicitly.
- Budget 1: High only, unless `shared_single_worker` is set. That explicit degraded policy routes all three lanes to one shared worker and gives up isolation.
- Budget 0: no workers. Synchronous borrowed work runs serially on the caller. Every asynchronous lane rejects with `UnsupportedLane`; an accepted handle with no thread able to complete it is never returned.
- Startup is staged: either every worker starts, or all started workers are stopped and joined, all storage is freed, and `create` returns `StartupFailed`.

## Scheduling, metrics and trace

- **Claim policy.** Each lane keeps one FIFO band per urgency, with credits `weights` (default 8/4/1) per round. A claim takes the first band, in the order Urgent, Normal, Background, that has both work and credit. When no non-empty band has credit, all credits reset. Empty bands bank nothing.
  - So while Background has work, at most `weights[0] + weights[1]` (12) other claims precede it.
  - A lane's band order is exactly reproducible from the trace (`tests/jobs_sched.str` checks it against a model).
- **Reprioritization.** `reprioritize(task, urgency)` moves a READY task to the back of its new band, or re-bands a WAITING task. It refuses once the task has been claimed.
- **Metrics.** `class_metrics()` reports per class:
  - submissions, admissions and rejections by reason
  - outcomes, and claims by band
  - ready→claim wait and claim→publish run time (total and maximum)
  - peak queue depth and peak records

  `lock_metrics()` counts scheduler-lock acquisitions, contended acquisitions and wait time.
- **Trace.** With `trace_capacity > 0`, a fixed ring records Admit, Ready, Claim, Publish, Settle, Reject, Cancel, Deliver, Stale and Reprioritize events: time, class, band, record, generation and thread. The oldest entries are overwritten and counted as dropped. Events are written under the lock, so the ring is totally ordered.

## Data model

All records are allocated once, at creation, in fixed arrays. Their addresses never move (no `Vec` growth under live mutexes).

- **Task records:** each class has its own quota (`ClassConfig.max_tasks`), so Low filling its records cannot block High admission. Records carry:
  - identity: generation, runtime id, state
  - scheduling: class, urgency, eligibility
  - the body: function and context pointer, plus an optional capture cleanup
  - the outcome: status, an inline value word, and an optional payload (pointer, size, drop function)
  - bookkeeping: pending-prerequisite count, policy, cancel flag, an intrusive ready link, in/out edge lists, group membership, delivery reservation and reference counts.
- **Edges:** a fixed pool (`max_edges`). One edge record sits on the producer's out-list (until the producer settles and activates successors) and on the successor's in-list (until the successor is freed, so an all-settled body can read each input's outcome through `Exec.input`). An edge holds a reference on its producer, so the producer's record outlives every successor that can read it. Freeing walks prerequisites with an explicit worklist, so a long chain is freed without recursion.
- **Groups:** a fixed table (`max_groups`) with generation, state (Open, Sealed, Settled), member counts by outcome, a cancel flag and an out-edge list.
  - Tasks join through `Desc.group` while the group is open. `group_seal` ends admission; an empty sealed group settles at once.
  - `group_cancel` suppresses members not started yet and is visible to running members through `Exec.cancelled`.
  - `group_release` seals a group that is still open; the record is reused once the group settles and no successor reads it.
  - As a prerequisite, a group counts as succeeded only if every member succeeded.
- **Owner queue:** a ring of record indices (`max_owner_backlog`). A task is *owner-bound* if it has a `deliver` callback or `owner_cleanup`. Its slot is reserved at admission (`Full` when none is left, with the caller keeping ownership), so publication never waits for a slot.
- **Handles:** `Task { runtime id, index, generation }` and `Group { … }`. A stale generation, a released index or another runtime's id gives `Stale`, never another task's data.

## Locks

The first correct version uses one scheduler mutex (`Runtime.mu`) for all bookkeeping, plus one condition variable per class (work available) and one for state changes (drain/wait).
- There is one lock, so there is no lock order to violate.
- Bodies, capture cleanups, payload drops and owner callbacks always run with `mu` released.
- Waits on conditions loop on predicates, and signals happen while state is still protected.
- Per-class locking will come only if Gate 6 measurements show the global lock as a bottleneck.

## Task lifecycle

```
admitted ─▶ waiting (pending > 0) ─▶ ready ─▶ claimed/running ─▶ cleaned ─▶ published ─▶ settled
            └──── cancelled before claim, or prerequisite failed (all-success) ─▶ cleanup only ─▶ published ─▶ settled
```

- **Cleaned:** the capture cleanup has run, outside the lock, on a worker (or on the owner for owner-only captures).
- **Published:** the outcome is immutable and readable through `poll`/`take`. Publication happens before dependents are activated.
- **Settled:** publication is done, dependents have been notified, group accounting is done, and owner delivery (if any) has completed. Drain counts settled tasks. For tasks that are not owner-bound, settlement follows publication immediately on the worker. For owner-bound tasks it happens in `pump`.
- **Freed:** the record returns to its class's free list only once it is settled, every handle is released, and no successor still references it.

Each race is decided at exactly one point, under `mu`:
- **Cancel vs claim:** whichever takes `mu` first.
- **Cancel vs completion:** the body's returned status wins once the body has started. A cancel request then only sets the flag the body may poll.
- **Last prerequisite vs registration:** registration counts already-settled prerequisites before the successor becomes runnable.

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
2. `CancelPending` mode only: every task that has not started is suppressed (cleanup only). Running bodies see `cancelled()`.
3. Drain: wait until every admitted task has settled, serving owner delivery when called on the owner.
4. Wait until attached producers have detached.
5. Join the workers.

On the deadline, `shutdown` returns a `DrainReport` and keeps everything alive (workers, records, handles), so it can be called again. The report has counts by state, the number of attached producers, and up to 16 unresolved task handles. `drain` is the same barrier without closing, and can be repeated. `destroy` shuts down without a deadline, then drops untaken payloads and frees storage.

All three are refused on a worker of the runtime and inside an owner callback. `destroy` off the owner thread is refused, without closing, while owner-bound work is outstanding.

**Producer lifetime protocol.** A thread other than the owner that will call into the runtime first calls `attach_producer` (false once closed), and calls `detach_producer` as its last use of the runtime pointer. Shutdown completes, and `destroy` frees, only after every producer has detached. This is the only safe way for an external thread to race `destroy`. Without it, the caller must join its producers before destroying.

## Rejections and ownership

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
| `Runtime.create` | all fixed storage: records, edges, groups, owner ring, trace, drop queue; and the threads | until every worker reaches its loop | no |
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

## Ownership and cleanup by outcome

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

The seeded trials (`tests/jobs_soak.str`) check the first eight rows on every run:
- exactly one cleanup per admitted ctx, and none per refused one
- no body run twice
- payloads = drops + takes

## Graph cycles

An edge may only come from an already-admitted task or a **sealed** group. A sealed group cannot gain members, so a task can never depend, directly or through a group, on a group it belongs to. Group-based cycles are therefore impossible by construction, rather than detected. Task-to-task edges always point from older to newer records, so they cannot form cycles.
