# Rails

Status: proposal, 2026-12-13. The review's decisions are recorded near the end. Like the other
design documents, this one goes only once all of its work is done and verified: then the source and
SPEC carry the result.

## What rails is for

Strata promises little: a release build wraps on overflow and does not check bounds, and the
expected way of working is a `--debug` build before a release one, which stops the program on the
cheap checks (overflow, bounds, stale views, a collection on two threads, and from M308 bad frees,
misaligned pointer casts and corrupt tags). Rails is the deeper check a developer runs when they
choose to, and before shipping: `strata rails` finds what `--debug` cannot, and says plainly what
it checked and what it could not. It is not part of building, and nothing in a normal build pays
for it.

## What it must catch that `--debug` does not

Found this week by probing `--debug` builds: a write after free and a wrong-size free pass
silently; a double free is Windows' heap-corruption crash with no file or line; a misaligned
`*i64` is accepted; a `match` on a corrupt tag takes no arm. M308 makes the cheap ones checks.
What is left needs more than a few instructions:

- **Memory, exactly:** every read or write outside its block, including through
  integer-to-pointer arithmetic (`(base as i64 + off) as *T`, common in the audio and text kits);
  a pointer that lands inside the *wrong* live block; every use after free; every read of memory
  never written; every misaligned access, not only at the cast.
- **Invalid values:** a `bool` that is not 0 or 1, a choice tag that names no variant, caught when
  the value is loaded rather than when a `match` meets it.
- **Threads:** data races on plain memory, deadlocks and lock-order inversions, and bugs that
  appear only in some thread orders.
- **Resources:** blocks never freed, Windows handles never closed or used after closing.
- **The edges of what was run:** code no test reached, where none of the above was checked.

## What the better tools do

**Interpreters.** *Miri* runs Rust's mid-level IR and reports undefined behaviour as it happens:
out-of-bounds access, use after free, uninitialised reads, invalid values (a `bool` that is not 0
or 1, a bad enum tag), data races with partial weak-memory emulation, aliasing violations, and
leaks at exit. It runs one thread at a time, far slower than native code, and finds only what the
runs it makes reach. Its modes are flags: `-Zmiri-many-seeds` runs the program under many seeds
(thread orders and other choices), `-Zmiri-strict-provenance` refuses integer-to-pointer casts,
the aliasing model is selectable, and host isolation (no files, environment or real randomness)
is the default and can be turned off. Foreign calls go through a fixed list of emulated
functions ("shims"); an unknown one stops the run.

**Instrumented builds.** The sanitizers compile checks into the program. *AddressSanitizer*:
out-of-bounds and use after free with shadow memory, about 1.5x to 4x slower and 2x to 4x the
memory. *MemorySanitizer*: reads of memory never written, by tracking which bits are set through
every operation. *ThreadSanitizer*: data races from happens-before with vector clocks (Go's race
detector is built on it), typically 5x to 15x slower. *UndefinedBehaviorSanitizer*: overflow,
bad shifts, misalignment, out-of-range enum loads, calls through a function pointer of the wrong
type. *LeakSanitizer*: costs almost nothing until exit, then finds blocks no longer reachable.

**Binary checkers.** *Valgrind* runs an unmodified program: Memcheck checks every read and write,
Helgrind finds data races and lock-order violations, DRD the same with less memory, Massif
profiles the heap (about 20x slower). On Windows, *Application Verifier* checks heaps (page heap:
a guard page after each block), handles (invalid use), locks (critical sections, SRW locks),
virtual memory and thread-local storage, on the real program, foreign code included. It finds only
what runs, and its documentation stresses pairing it with coverage.

**Thread schedulers.** *loom* runs a small concurrent test under every thread order, exhaustively.
*shuttle* runs larger ones under random orders, and its PCT scheduler aims at bugs that need only a
few preemptions, which most do. Exhaustive checking does not scale past small primitives.

**Static analysers.** *Infer*: Pulse finds null dereferences and resource leaks across functions,
RacerD data races in code that takes locks, both preferring certain bugs to complete coverage.
*go vet*: format strings, locks copied by value, results thrown away, cancel functions never
called. *Kani* proves properties of Rust code by model checking.

**Release audits.** *cargo-deny*: licences, banned or duplicate dependencies, sources, advisories.
*cargo-semver-checks*: a library's public interface against its last release, built to give no
false alarms. *cargo-geiger*: how much `unsafe` code a project and its dependencies hold.
*Reproducible builds*: build twice, compare, explain differences (diffoscope).

## What rails takes

- **An interpreter as the core** (Miri). Strata already has one: the compile-time interpreter runs
  the compiler's IR with memory as regions, an address carrying its region's number, so an access
  outside any value is caught. It refuses foreign calls, module-level `var`s and side effects;
  rails adds them, with regions for heap blocks that die when freed, a record of which bytes have
  been written, and checks on every load.
- **Seeds for every choice** (Miri, shuttle): thread order, and anything else the interpreter
  decides, comes from a seed; a failure names its seed and replays exactly.
- **A native mode** (Application Verifier, page heap) for what the interpreter cannot run (the
  window and audio-device kits, anything calling foreign code without a shim): the real program,
  with a guard page after each heap block and handles and locks checked, by Strata's own `std` in a
  rails build, not by an outside tool.
- **Static checks** (go vet, Infer, cargo-geiger) for what can be seen without running: certain
  findings are reported as findings; likely ones as hints.
- **Release audits** (cargo-semver-checks, reproducible builds, cargo-deny, coverage) gathered
  into one check.
- **Levels** (nextest's profiles, run whole rather than set up each time): a few named steps from
  quick to thorough, each including the one before.
- **Checks compiled into the program** (the sanitizers) as a second, faster engine beside the
  interpreter (see "Speed: two engines").

Left out: aliasing models (Strata has no borrow rules to break); exhaustive thread orders except
for small tests that ask (loom); proofs (Kani).

## A tool of its own

Rails is a separate program, `strata-rails.exe`, so the compiler carries none of it and nothing in a
build depends on it:

- It is built from this repository and uses the compiler as a library (`src/lib.rs`): the exact
  engine runs the program the compiler's type checker gives and the compiled engine needs its code
  generator, so it cannot be an outside program reading executables.
- It is built and released with `strata.exe` and refuses to run with a compiler from another build,
  since it must run exactly the IR and check exactly the `std` that compiler makes (Miri ships
  inside Rust's toolchain for the same reason). The compiler's library carries its build, a hash of
  its version and source (`strata::BUILD`, `strata version --build`); `strata rails` hands rails
  its own, and rails run directly asks the `strata.exe` beside it.
- `strata rails ...` starts `strata-rails.exe` when it is installed beside the compiler, as
  `cargo miri` starts Miri, and says how to get it when it is not; `strata-rails` can also be run
  directly. It is not called `rails`, which is Ruby on Rails' command.

What keeps the compiler clean, in its source as well as its executable:

- Rails is a crate of its own, `rails/`, in a Cargo workspace with the compiler (the repository's
  own crates, so the rule of no outside crates holds). Both engines, the shims, the static checks,
  the audits and the report live there.
- The compiler gains only general extension points, nothing named for rails: read access to its
  checked program and its IR through its library, and one place to run an extra pass over the IR
  before code generation, which the compiled engine uses to put its checks in.
- What rails needs to know beyond them it works out itself, and keeps up with the language itself:
  the compiler is never changed to carry facts for rails. Rails falling behind the language is a
  cost rails pays; the compiler, and so the language, never pays it.
- Rails' own `std` modules (the guard-page allocator, handle and lock tracking) live in `rails/` and
  take the place of `std`'s when rails builds a program; `std/` does not change.
- The only rails code in the compiler is `strata rails`, which finds and starts `strata-rails.exe`.

## Levels

`strata rails [level] [file]` runs a project's checks at a level, and each level runs everything
the one below it does, so one command fits each moment and no script strings checks together:

| Level | When | Adds | Time |
|---|---|---|---|
| `light` | any time, before a commit | `static` (R4); the tests in `--debug`; no compiler warnings; `strata fmt` leaves every file as it is | seconds |
| `moderate` | before merging, routinely | the tests in release too; `native` (R3) over the tests; a reproducible build (built twice, byte for byte the same) | minutes |
| `heavy` | before shipping | `memory` (R1) over the tests; `threads` (R2) over the tests that start threads, with a few seeds; the `audit` (R5) | longer |
| `full` | a release that must be certain | `threads` with many seeds, and every order for small tests; `mutate` (R6) | hours |

A run produces a report, not a pass or a fail: what each check found (findings, and hints apart),
what it could not check (foreign calls passed through, code never reached, memory given to foreign
code) and how to replay each finding. Judging it is the developer's. `--json` gives the same
report to tools. The exit code says only whether rails could run.

Each check is also a flag of its own, for when one is all that is needed: `--memory`,
`--threads`, `--native`, `--static`, `--audit`, `--mutate`. Flags without a level run only those checks
(`strata rails --memory --test parse`, `strata rails --static --audit`); with a level they add to
it (`strata rails moderate --memory`). There is no default: with neither a level nor a flag, rails
runs nothing and lists the levels and checks to choose from.

A project can adjust its levels in its manifest, as nextest's profiles adjust its runs: move a
check to another level, set the seeds. Scripts are left for what is outside rails (publishing, CI
glue).

## The checks

Each check runs a program, or with `--test` the `test` blocks through the test runner
(REFERENCE.md §11), one result per test, whether a level chose it or its flag did. A test runs in
a run of its own, as the runner would run it alone: the test program, told the test's number on
its standard input and the runner's environment, in the project's root; it passes when it writes
the runner's mark for a pass, or stops with the text it `expects`. Each test's findings, leaks and
memory not checked are its own, and the report says how to run it again (`--test name`).

### R1. `memory`

The program in the interpreter, one thread at a time:

- every load and store checked against a live block and its bounds; alignment where the language
  asks for it: an integer made a pointer (as `--debug` checks) and an atomic access, which is not
  atomic unaligned (a pointer may otherwise reach any address, as x86-64 reads and writes at any
  address and `std` relies on it);
- a pointer made from an integer must land in a live block, and is checked against that block from
  then on (with `--strict`, any integer-to-pointer cast is refused, as Miri's strict provenance);
- each byte records whether it has been written; reading one that has not stops the run, naming
  where the block was made;
- a `bool` or a choice is checked when loaded;
- `free` checks the block is live and the size and alignment are the ones it was made with;
- at exit, every block not freed is reported with where it was made.

The program runs as its `--debug` build does, every check of the compiler's in it, except that
`debug_build()` is false: `std`'s own heap checks (headers, fill patterns, a quarantine of freed
blocks) would hide each block's real life from rails, which checks it exactly.

Foreign calls go through shims for what `std` calls (heap and virtual memory, files, time,
threads, synchronisation, environment), each checking how it is used. Any other call stops with
its name. Files and the environment are the host's (`--isolate` replaces them with empty ones and
a fixed clock, as Miri's default does).

- Each of Windows' allocators (`HeapAlloc`, `LocalAlloc`, `GlobalAlloc`, `CoTaskMemAlloc`,
  `VirtualAlloc`) makes blocks only its own free may give back; a leak names its allocator, and
  where `std` made a block on the program's behalf, the program's own call that asked for it.
- Threads run one at a time, in turn: a thread runs until it waits for another (a lock, a condition
  variable, an event, a join), sleeps, spins or has run a slice of instructions, so a run is the
  same every time. Locks are checked as they are used: one released by a thread that does not hold
  it, or taken again by the one that does. When no thread can go on, the wait with the nearest
  time limit runs out; with none, every thread waits for another, and that is a deadlock, reported
  with what each waits for and where.
- `--isolate` gives the program no environment variables, a file system in memory that starts
  empty, and a clock that starts at a fixed time and moves only with the instructions run and the
  waits that run out, so two runs see the same.
- `--native-calls` makes a call with no shim for real: each block it is handed is copied into real
  memory for the call and back after it, and from then on counts as written and is listed as not
  checked. A function of the program's, a handle rails made, or a float cannot be handed over: the
  run stops, saying which. A read through an address foreign code gave back ends the run as
  unchecked, not as a finding.
- A program under rails has no executable file of its own: `GetModuleFileNameW` names where it
  would be (the source file, made a `.exe`).
- Rails keeps far more than the program does (each byte and whether it was written, where each
  block was made and freed, and with `threads` each byte's last accesses), so it limits itself:
  half the machine's memory, or `--max-memory <GB>`. It looks at what it has taken every million
  instructions and before a large allocation, and a run that would pass the limit ends there,
  reported as not checked to the end with why, the next test going on; Windows is asked to refuse
  it memory a quarter past the limit, should anything grow between two looks. A block's record of
  accesses goes with the block.

### R2. `threads`

`memory`, plus threads run by a scheduler that rails controls:

- every plain access is checked for a race with happens-before (vector clocks, as ThreadSanitizer
  and Go's race detector), atomics counting as synchronisation in the order they ask for;
- a cycle in the order locks are taken is reported even when the run did not deadlock (Helgrind);
  a run where every thread waits is reported as a deadlock with each thread's place;
- `--seeds N` runs N thread orders, random with PCT's bias toward few preemptions (shuttle,
  Miri's many seeds); `--exhaustive` tries every order, for small tests.

In practice (M325): `threads` is `memory` run in many thread orders, each program or test first
in turn (seed 0), then under seeds 1 to N (8 unless `--seeds` says), or with `--exhaustive` every
order up to 2000; the first order that finds something is reported, with `--seed n` (or
`--exhaustive`) in its replay. A thread may give way to another at each synchronising step: a lock
taken or given back, an event set, a semaphore released, a thread started, an atomic access;
between them each thread runs on, since the order of its plain accesses changes nothing
happens-before can see. Each byte keeps its last write and each thread's last read since, from
the moment a second thread starts. A lock taken while others are held adds to the order locks are
taken in, and a cycle there is a finding even when this run did not deadlock. Atomics synchronise
in the order the program wrote, which the compiler keeps in its IR (x86 needs only whether one is
sequentially consistent): a `Relaxed` flag publishes nothing, so data read after it races with
its writer, as it would on a processor that orders less; fences act as C++'s do.

### R3. `native`

The real program, built with rails' `std`: each heap block placed against a guard page and freed
blocks held unmapped for a while (page heap), so an overflow or a use after free stops the
program at the instruction; Windows handles tracked from creation to close (a leak, a double close,
use after close); locks checked for release by their owner and for a cycle in their order. Fast
enough for programs the interpreter cannot run, less exact than `memory`.

In practice (M327; the user chose rails' own copies of `std`'s modules, 2026-12-14): rails' copies
of `std.mem`, `std.sync`, `std.fs`, `std.mmap`, `std.pipe`, `std.proc` and `std.testrun`
(`rails/std/`, compiled into rails) are written over a copy of `std` (`%TEMP%\strata_rails_std_<hash>`,
made once for each `std` and rails), and the program is built `--debug` with it and run for real,
each test in a process of its own. Every heap block and arena allocation has pages of its own
ending against a guard page: reading or writing past its end, or after the free (the last 8192
freed blocks stay reserved), stops the program at the instruction, as do a second free, a free of
an address no block starts at and a free at the wrong size. A `Mutex` knows its owner: a release by
another thread, taking it again, or waiting on a condition variable without it is reported, and a
cycle in the order locks are taken is reported even when the run did not deadlock. A handle closed
when it is not open (closed before, or never opened), a thread waited on after its handle was
closed, and the handles a test leaves open (the process's count before and after it) are reported.
Each stop writes `rails native: ...` and the stack, read into the same report as `memory`. A rails
test checks that each copy keeps every `up` declaration of `std`'s module, so a copy cannot drift
unnoticed.

### R4. `static`

No program runs. Certain findings:

- a value of a must-free type (a handle, a `Vec`, an owner with `free`) that some path drops
  without freeing (Infer's resource leaks);
- a lock or a record holding one copied by value (go vet's copylocks);
- a module-level `var` written from code a thread entry reaches and read elsewhere, without an
  atomic or a lock (RacerD);
- a `panic` or `unreachable` that a `test` shows can be reached with ordinary input.

These are findings; everything else in `static` is a hint.

Hints (reported, never stop): an `as` that may cut a value short, a local that hides another,
integer-to-pointer arithmetic where a slice would do. And a map of the unchecked surface
(cargo-geiger): per module, the raw pointer arithmetic, integer-to-pointer casts and foreign calls,
the places neither the compiler nor `--debug` can check.

In practice (M328): `static` reads the compiler's checked program and looks at the program's own
files, never `std`'s or the shipped kits'. A type is must-free when it has a `free`, `destroy` or
`uninit` method taking only itself, or a `close` and none of those, as `std` and the kits name their
releases (167, 21, 1 and 10 of them). A local made by a call of such a type is dropped when nothing
frees it and nothing takes it (returned, stored, handed by address to anything but its own methods,
or emptied by one of its methods that gives back another must-free value, as a builder's `build`
does), or when a `return` or `try` comes before a free not deferred; a `_` name is let go on
purpose. A copy of a record holding a `sync.Mutex` is one read out of a place (a variable, field,
element or dereference) by `let`, assignment or a by-value argument, not a fresh value. A
module-level `var` is shared when code a thread entry reaches (through `sync.spawn` or
`CreateThread`) writes it, in a function that takes no lock, and other code reads it, neither
through an atomic. The panics reported are those of the program's code that a test declared
`expects panic` reaches, the user's reading of R4 (2026-12-14). Findings, hints and the surface come
in the report, and with `--json` as one object.

### R5. `audit`

What a release needs beyond correct code:

- the code no test reached, by module (coverage);
- each kit's public interface against the version it replaces: a removed or changed `up`
  declaration is a breaking change the version must say (cargo-semver-checks);
- each dependency pinned to a version from the kit store, listed with its version (cargo-deny);
- no stack-depth warning.

### R6. `mutate`

Whether the tests would notice a mistake. Mutation testing changes the program slightly (`<` to
`<=`, `+` to `-`, a condition to `true`, a constant by one), runs the tests, and expects one of them
to fail; a change that no test notices marks code no test really checks.

Its cost is building: a tool that rebuilds for each change (as cargo-mutants does) takes hours on a
real project. The faster tools avoid the rebuild, and rails can do both of their tricks through the
compiler's extra pass before code generation:

- **Mutate the IR, not the source**, after type checking, as PIT mutates Java bytecode and Mull
  LLVM IR; only the code of the files tested, not `std`, the kits they use, or the tests.
- **Build every mutant into one program behind a switch** (mutant schemata, as Stryker does): each
  mutation point is the original or mutant `k` when `k` is chosen at the start of the run. One
  build serves every mutant; the same pass records which points each test reaches.

`--mutate` runs the tests once normally through the test runner, which records each test's time and
the points it reaches (REFERENCE.md §11); then, for each mutant, runs only the tests that reach it,
with a time limit a few times their normal time (a mutant that turns a loop endless is caught by
it). The report lists the mutants no test noticed, by file, line and change. Some changes cannot be
noticed (they do not change what the program does), so they are findings for a person to read,
like everything else in the report.

In practice (M322): the changes are `<` and `<=`, `>` and `>=`, `==` and `!=` each into the other,
`+` and `-` likewise, `*` into `+`, a whole number into one more, and a condition turned round,
each only where the line shows it (the address and length arithmetic the compiler makes for
`a[i]` or `a[lo..hi]` is its own); the test program is a `--debug` build, whose IR keeps where each
statement is, and the code of `--debug`'s own checks (a branch to a stop, what decides it, and
the stop itself) is left as it is, while the arithmetic it checks is changed like any other. Tests that expect the program to stop are left out, and so are tests that fail as the file
is written, which the report names. A change no test reaches is listed apart: no test could notice
it. `--test name` mutation-tests against those tests alone, and `--json` gives the report to tools.

## Speed: two engines

Measured on 2026-12-13: a tight loop of array reads, writes and arithmetic, a million times, takes
569 ms in the compile-time interpreter and about 1.7 ms as native code (8.7 ms with the process
start of about 7 ms), some 300 to 450 times slower, before any of rails' checks. The interpreter was
built for constants (it counts steps against a limit, about 25 for each turn of that loop) and not
for speed.

- **The exact engine**, an interpreter built for running programs rather than constants:
  instructions decoded once into flat arrays, values in fixed slots, blocks found through a table.
  It runs the checked program, the type checker's result, which it turns into its own instructions,
  not the compiler's IR: every load there knows its type, so a `bool`, a choice's tag and a packed
  field's alignment are checked as the type says, which the IR (where a `bool` is any byte) cannot
  tell. It should be several times faster than today's; how much is to be measured, not promised.
- **The compiled engine**, as the sanitizers are: the compiler puts the checks into native code,
  with shadow memory recording which bytes belong to a live block and which have been written, and
  the race checks of ThreadSanitizer. Published figures put that kind of checking at about 1.5 to
  4 times native for memory (AddressSanitizer) and 5 to 15 for races (ThreadSanitizer). It is less
  exact: a pointer that strays into another live block is not noticed.

`heavy` runs `memory` and `threads` on the compiled engine, and `full` on the exact one;
`--exact` chooses the exact engine at any level or with a check's flag. The exact engine comes
first, and it is the reference the compiled engine is checked against.

## Decisions (2026-12-13)

- Rails runs at levels, each including the one below, built from the checks; the levels and the
  checks are not separate modes.
- Each check is also a flag of its own: alone, flags run only those checks; with a level, they add
  to it.
- Rails is a tool of its own, `strata-rails.exe`, built from this repository on the compiler's
  library, released with `strata.exe` and locked to its build, and started by `strata rails`.
- Rails is its own crate, `rails/`, in a workspace with the compiler; the compiler gains only
  general extension points (its IR through the library, an extra pass before code generation),
  and rails' `std` modules replace `std`'s in rails builds without changing `std/`.
- There is no default: `strata rails` with neither a level nor a flag runs nothing and lists the
  choices.
- The levels `light`, `moderate`, `heavy` and `full`, with the checks placed as in the table.
- A foreign call with no shim stops `memory`, naming the call; `--native-calls` makes the call for
  real instead, and the report lists the memory handed to it as unchecked from then on.
- `native` is built from Strata's own `std`, not from Application Verifier: nothing to download, it
  sees inside Strata's own allocators (an arena's blocks, which Windows' heap checks cannot), and
  its findings join the same report. Application Verifier can still be run beside it.
- Rails reports; it does not pass or fail. Coverage and surviving mutants are reported like
  everything else, with no floor.
- A kit's manifest names its licence, and `audit` lists the licence of the project and of each kit
  it uses (cargo-deny's licence check, as a list).
- Two engines: the compiled one for speed at `heavy`, the exact interpreter at `full` and with
  `--exact`; the exact engine is built first.
- (2026-12-14) Rails is self-contained: what it needs to know beyond the compiler's checked
  program, IR and extra pass it works out itself. The exact engine turns the checked program into
  its own instructions, knowing each value's type, rather than having the compiler's IR record types
  for it; the compiler carries no upkeep for rails, and if rails falls behind the language, the
  language still works.
- (2026-12-14) Mutation testing is rails' check `mutate` (R6), at `full`: its pass goes through the
  compiler's extra pass before code generation, which it brings in for the compiled engine to use
  later. The test runner keeps only the room for it (REFERENCE.md §11).

## Milestones

In `ROADMAP.md`, Waves 51 to 53, each with a kit, after the testing waves (rails runs `test` blocks
through the test runner, REFERENCE.md §11):

1. M318: `strata-rails.exe`, the `rails/` crate on the compiler's library, the version lock and
   `strata rails`.
2. M319: the exact engine with `memory`'s checks.
3. M320: the shims, `--native-calls` and `--isolate`.
4. M321: tests under rails, the report and `--json`.
5. M322: `mutate`, with the compiler's extra pass before code generation.
6. M325: `threads`.
7. M327: `native`.
8. M328: `static`.
9. M330: the compiled engine, through the same extra pass.
10. M331: `audit`, with the manifest's `license` field.
11. M332: the levels, the flags and the manifest's adjustments; SPEC and REFERENCE describe rails,
    and this document goes once all of it is verified.

## Sources

- Miri: https://rust.googlesource.com/rust/+show/refs/heads/main/src/tools/miri/README.md and
  https://github.com/rust-lang/miri; foreign-call shims:
  https://doc.rust-lang.org/nightly/nightly-rustc/src/miri/shims/foreign_items.rs.html; limits
  across foreign calls: https://www.arxiv.org/pdf/2404.11671v7
- AddressSanitizer and ThreadSanitizer: https://LLVM.org/devmtg/2011-11/Serebryany_FindingRacesMemoryErrors.pdf
  and https://clang.llvm.org/docs/ThreadSanitizer.html
- UndefinedBehaviorSanitizer: https://prereleases.llvm.org/16.0.0/rc3/tools/clang/docs/UndefinedBehaviorSanitizer.html
- MemorySanitizer's algorithm: https://llvm.org/docs/doxygen/MemorySanitizer_8cpp_source.html;
  LeakSanitizer: https://clang.llvm.org/docs/LeakSanitizer.html and
  https://maskray.me/blog/2023-02-12-all-about-leak-sanitizer
- Go's race detector: https://arxiv.org/pdf/2204.00764
- Valgrind's tools: https://valgrind.org/info/tools.html
- Application Verifier: https://learn.microsoft.com/windows-hardware/drivers/devtest/application-verifier
- shuttle and PCT: https://docs.rs/shuttle and https://github.com/awslabs/shuttle
- Infer: https://fbinfer.com/docs/checker-pulse and https://www.fbinfer.com/docs/checker-racerd
- go vet: https://go.dev/src/cmd/vet/doc.go
- cargo-deny: https://embarkstudios.github.io/cargo-deny/checks; cargo-semver-checks:
  https://github.com/obi1kenobi/cargo-semver-checks
- Reproducible builds: https://reproducible-builds.org/tools/; Kani:
  https://model-checking.github.io/kani/print.html
