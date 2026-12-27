# Graphs and nodes

[Strata](../README.md) · [Roadmap](../ROADMAP.md)

**Not built.** This is a direction, not an agreed design, and it is not on the roadmap. It was written on 2026-12-11 and last checked against Strata `v1.8.1`. It records where graph modules and asynchronous work are expected to go, and why.

## Graph modules

Ordinary Strata is written bottom-up: modules form a graph with no cycles, and a module is checked in order, each declaration defined before it is used. An `snode` groups functions at one position so that they may call one another in any order.

A **graph module** is a file marked as one: instead of being read in order, it sets up `snode`s and **wires** between them. What the graph means comes from what its `snode`s contain:

| The `snode`s hold | The wired graph is |
|---|---|
| functions that call each other | a structural graph of code |
| processing steps with inputs and outputs (as the audio kit's buses are today, by hand) | a dataflow graph |
| state and handlers for events | a state machine, or an event-driven system |
| work that waits on input or I/O | concurrent work, run by a scheduler (below) |

The audio kit already builds such a graph by hand: the buses of [`kit/audio/mixer.str`](../kit/audio/mixer.str) go into one another, with sends and effects between them, and are put in order whenever something is joined. A graph module makes that structure something the language knows.

## Wires

A wire is a **queue** by default: what one node sends, another receives. A node waiting for input holds no thread and no stack; it is data (its state) until something arrives on one of its wires. Some wires will need a thread of their own, such as one leading into a foreign call that blocks and cannot be made asynchronous; that is an inner design question.

## Concurrency through the graph

A scheduler in `std` runs nodes that have input waiting, on a pool of about one thread per processor. Completed I/O from the Windows completion port (`std.iocp`) arrives as input on the wire of the node that asked for it. So a hundred thousand idle connections are a hundred thousand small records, and waiting costs no thread.

This gives what `async`/`await` is used for, without a second kind of function and without the compiler turning functions into hidden state machines: the state machines are written as nodes, and their connections as wires. What it gives up is straight-line code that waits in the middle of a function ("read, then look up, then reply" becomes a node with three states, or three nodes in a chain); sequence helpers in `std` (below) recover most of that.

What it rests on exists: queues (`std.spsc`, `std.chan`, `std.workdeque`), atomics (`std.atomic`), thread-locals, completion ports (`std.iocp`) and the escape check. `kit.jobs.runtime` already has some of its parts, written as a library: workers, dependencies between tasks, and scopes whose work ends before they do.

## Why this direction

| Model | Who | Verdict for Strata |
|---|---|---|
| Threads and blocking calls | today's `std.sync` and `kit.jobs` | Simple and visible, and stays for ordinary programs; does not scale to many thousands of waits, since each waiting thread holds a stack. |
| Fibers, green threads | Go, Lua, Windows fibers | Rejected. Windows added fibers in 1996 for SQL Server; by 2005 Microsoft advised against SQL Server's fiber mode, and its successor (user-mode scheduling, 2009) was deprecated in 2018. Fiber-safe thread-local storage slowed every access, and a fiber moving between threads would see the wrong thread-locals (M263). |
| Stackless `async`/`await` | Rust, C#, C++20, JavaScript | Rejected as keywords. Functions become two kinds (async can only be called from async), against one way per concept; frames are allocated on the heap unless the compiler can avoid it (C++20), or future types grow very large when nested (Rust). |
| I/O as a capability passed in | Zig 0.16 (`Io`, `io.async`) | A candidate complement: code that does I/O says so in its signature, as code that allocates takes an `Allocator`, and the caller chooses blocking, a thread pool or the graph's scheduler. Critics note the colour moves into the parameter rather than disappearing. |
| State machines over completion ports | Microsoft's recommended server pattern | The model this direction adopts, with the graph making the state machines and their connections explicit. |
| Structured concurrency | Trio nurseries, Swift task groups | Adopted as a layer: work started in a scope finishes before the scope ends, so it may use the scope's locals, which the escape check can rely on. Reads like `defer`. |

## The `std` layer

Everyday programs should not build everything from nodes and wires:

| Piece | Purpose |
|---|---|
| The scheduler | a thread pool that runs nodes with input waiting, fed by completion ports |
| I/O nodes | files, sockets and pipes whose completions arrive on a wire |
| Timers and timeouts | wake after a time; give up when nothing arrives |
| A blocking node | a wire on a thread of its own, for calls that cannot be asynchronous |
| Merge and select | wait on whichever of several wires delivers first |
| Bounded wires | a full wire makes its sender wait, so a fast producer cannot flood memory |
| Cancellation | stop a subgraph cleanly, running its `defer`s |
| Structured scopes | everything started inside finishes before the scope ends |
| Bridges to ordinary threads | send into a graph from normal code; wait for a result from it |
| Sequence helpers | "read, then parse, then write" as a short chain, not a hand-built state machine |
| A deterministic test scheduler | run a graph step by step in tests, with no real threads or timing |

## Interactions to design for

- **Compile-time evaluation.** Constants are worked out in one pass because of define-before-use. A graph module orders its constants by dependency instead and reports a cycle.
- **Stack analysis.** The worst-case stack check (M287) treats an `snode` as a possible cycle; a graph module counts as one, so its depth is unknown unless shown otherwise.
- **The escape check** (M278). Cycles may occur anywhere in a graph module, not only where an `snode` marks them; structured scopes give it the rule for work that runs concurrently.
- **`stack.run`** (M286) runs one fiber to completion on the same thread, the narrow case the fiber critique does not cover, and is unaffected.

## Open

- How a graph module is marked, and how `snode`s and wires are written.
- What a wire carries (values, messages, completions), how it is typed, and its default bound.
- Which wires need a thread of their own, and how that is declared.
- Whether I/O is also passed as a capability (Zig's `Io`), beside the graph.

## Sources

- Andrew Kelley, Zig's New Async I/O: https://andrewkelley.me/post/zig-new-async-io-text-version.html
- Function coloring is inevitable?: https://blog.ivnj.org/post/function-coloring-is-inevitable
- Gor Nishanov, P1364R0, Fibers under the magnifying glass: https://www.open-std.org/jtc1/sc22/wg21/docs/papers/2018/p1364r0.pdf
- Bob Nystrom, What Color is Your Function?: https://journal.stuffwithstuff.com/2015/02/01/what-color-is-your-function
- Nathaniel J. Smith, Notes on structured concurrency: https://vorpus.org/blog/notes-on-structured-concurrency-or-go-statement-considered-harmful/
- Armin Ronacher, Threads beat async/await: https://lucumr.pocoo.org/2024/11/18/threads-beat-async-await/
- Rust project goal, async future memory: https://rust-lang.github.io/rust-project-goals/2026/async-future-memory-optimisation.html
- Raymond Chen, coroutine frame elision: https://devblogs.microsoft.com/oldnewthing/20231115-00/?p=109020
