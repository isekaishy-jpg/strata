# Testing

A design, worked out with the user on 2026-12-22, for what is added to `strata test`: tests that are
quicker to write and say more when they fail, groups of tests chosen by name, benches, and the
kits' tests taken out of the compiler's. Nothing here is built. When it is, what it says goes into
SPEC.md and REFERENCE.md §11, and this file is retired.

The runner stays as it is: one process a file, a crash one test's own, files in parallel, passes
kept, `testing.alloc`, and `strata rails` over the top. What the user decided is under "Decisions";
what was settled by survey and by the rule is apart after it. Measurements were taken on v1.9.7.

## What there is today

Of the 1,901 tests in `std`, `kit`, `tests`, `examples` and Strata3D2:

| | |
|---|---|
| Unwrap an error by hand, since `try` is refused in a test | 604 |
| Say `assert(false)`, most of them in a `catch`, where the error is lost | 487 |
| Assert inside a loop, where a failure does not say which round | 476 |
| Check that two floats are near | 234, with `near` written out in 24 files |
| Print "skipped" and count as passed | the audio device and engine tests |
| Use `kit.testing.prop`, `kit.testing.bench` or `testing.expect_output` | none |

A failed `assert` shows numbers, `bool`, text and plain choices. Of a record, an array, a choice that
carries something, or a call such as `near(x, 1.0, 0.001)`, it says only that it failed, though
`std.fmt` prints all of these.

## The design

### `try` in a test

```strata
test "a saved map loads" {
    let m = try load("tests/fixtures/small.map", &testing.alloc)
    assert(m.rooms == 3)
}
```

An error that reaches the test fails it, and the message gives the line of the `try` and the error as
`{}` prints it:

```
map.str:2: try load("tests/fixtures/small.map", &testing.alloc) failed
    the error: LoadErr.BadHeader(7)
```

`defer` runs on the way out, as it does in a function, so blocks are given back and what is reported
is the error and not a leak. In a test that `expects panic`, an error is a failure: it is not a stop.
The line matters: tests in Rust that return an error say what it was and not where.

### An assert that shows everything

- Every operand of a comparison is shown as `{}` prints it: records, arrays, slices, choices with what
  they carry, `?T` of these. A pointer is still not shown.
- Where the condition is a call that gives a `bool`, its arguments are shown.
- Long text and long arrays are shown from a little before the first place they differ, with where
  that is.
- **The variables of the loops around it are shown**: `i` of `loop i in 0..10`, and both of `loop i, x
  in cases`. A test over a table of cases needs nothing else to say which one failed.

```
map.str:9: assert(near(got, want, 0.001)) failed
    got:  0.75
    want: 0.5
    in the loop: i: 3
```

Each value is still worked out once, and only a test build carries what shows it. What that adds to
the time a test takes to build is to be measured, and the printing shared between asserts, not
written out at each.

### Skipping

`testing.skip("no sound device here")` ends the test there, as `panic` does, and it is neither a pass
nor a failure:

```
test the null device plays ... skipped: no sound device here
212 test(s) passed (3 skipped).
```

A skip is never kept in the cache, so the test is tried again next time. In `--json` its result is
`"skipped"`.

### Floats

`testing.near(a, b, within)` is whether two floats are within `within` of each other, that much
included. A NaN is near nothing.

### Many made-up inputs

`kit.testing.prop` moves into `std.testing`, where it will be found:

```strata
fn round_trips(src: *testing.Source) -> bool {
    let n = src.int(-1_000_000, 1_000_000)
    return parsed(printed_form(n)) == n
}

test "a number reads back as written" {
    testing.check(round_trips, 1000)
}
```

`check` fails the test itself. It says the smallest values it failed on, in the order they were made,
and the seed. The seed is fixed unless one is given, so a run does the same thing each time.

### Benches

```strata
bench "sort 256 numbers" {
    let xs = shuffled(256)              // set-up, not timed
    loop i in testing.rounds() {        // only this is timed
        var w = xs
        sort.quicksort(w[0..256], by_size)
    }
}
```

A `bench` sits beside the file's tests, may use what `test` items they use, and is built only in the
file's own test build. It holds one loop over `testing.rounds()`.

- **`strata bench [file] [name]`** builds in release and runs them one at a time. For each it gives the
  fastest run, the middle one, and the change since the last time on this machine, and calls it a
  change only where the middle halves of the two lots of runs do not meet.
- **`strata test` runs each once**, for one round, untimed: a bench that no longer builds or that stops
  is found there.
- **The compiler does not leave out what is timed.** In a loop over `rounds()` what the body works out
  is taken as used, and what it reads as perhaps changed. Without this the trap is silent: in the
  trial below, work whose result nobody used was removed. Go found the same and does this in
  `B.Loop`. `testing.keep(&x)` is there for a value the rule does not reach.
- **A time is not a test.** Nothing passes or fails by how long it took.

Tried as an ordinary iterator against `kit.testing.bench`, three runs of each:

| | As a loop | The kit |
|---|---|---|
| A sort of 256 numbers | 5,297 to 5,342 ns | 5,197 to 5,376 ns |
| One small calculation | 2.05 to 2.10 ns | 1.84 to 1.93 ns |
| An empty round | 1.83 to 1.87 ns | 0.22 to 0.23 ns |

The empty round is what is left to cure: `rounds()` should become a counted loop.

### Profiles

A profile is a group of tests with a name, in `strata.toml`:

```toml
[test.quick]
under = "100ms"

[test.audio]
only = ["tests/audio_*", "audio"]
build = "both"
timeout = "30s"
```

`strata test --profile audio` runs that group, and `strata bench` takes the same option. With no profile
everything runs, as today.

- `only` lists files and folders, relative to the manifest, and `*` stands for any part of a name.
- `under` takes the tests that took less than that when they last ran, which the runner keeps beside
  their passes. A test with no time yet runs. Nobody marks a slow test, so no mark goes stale.
- `build` is `release`, `debug` or `both`, and `timeout` is as `--timeout`. An option on the command line
  wins over the profile's.
- A file or a name given as well narrows the group further.
- **What a profile left out is always counted** at the end, so a short run is not taken for a whole one.
- A profile that does not exist is an error listing those that do, and so is an entry of `only` that
  matches no file.

Of the 1,636 tests of `std`, `kit` and `tests`, 1,358 finish in under 10 ms, 23 take over a second, and
the slowest 100 take 92% of the time.

### The kits' tests

`cargo test` runs `strata test --both` on every file of `tests`, `std` and `kit`
(`tests/strata_suites.rs`). Most of that is the kits, and most of theirs is not under `kit`:

| Tests | Files | Work, one build | |
|---|---|---|---|
| The language, in `tests` | 26 | 6 s | 3% |
| `std` | 50 | 21 s | 9% |
| In `kit` | 106 | 33 s | 14% |
| In `tests`, using a kit | 114 | 184 s | 75% |

- **`cargo test` keeps the compiler, the language and `std`.**
- **The kits' tests move to `kit/tests`**, with their fixtures, and `kit` has a `strata.toml` of its own
  with a profile for each area. `strata test` there runs them all. A language test that only borrows a
  kit stays where it is.
- **The profiles replace the lists of files** in `tests/run_*.ps1`, ten scripts, one an area. What those
  do besides (building examples, memory checks) stays in them.
- **Every kit test runs before a release**, as a step of its own. The kits find mistakes in the
  compiler that small tests do not; one found so gets a small test of its own among the language's,
  and `cargo test` holds it from then on.

## Decisions

The user's, 2026-12-22:

1. `try` in tests, asserts that show every value and the loops around them, a skip, and one `near`.
2. A `bench` block beside the tests.
3. Profiles in the manifest, to choose groups of tests.
4. The kits' tests out of `cargo test`, and called as profiles.
5. `kit.testing.prop` into `std.testing`; `testing.expect_output` and `--update` removed. Tests gather
   output with `testing.out` and compare it with text in the test, as 34 files do.

## Settled by survey and by the rule

- **`try` fails the test**, as an error returned from a test does in Rust and Zig.
- **Loop variables and not named sub-tests.** Go and Swift name each case of a table; the compiler
  already knows which round it is.
- **Profiles by file and by measured time, and no labels in the code.** The name and the place are
  nextest's (Rust); pytest marks each test instead. Files here are named by area already, and speed is
  measured.
- **A loop for what is timed, with the set-up above it**, as Go came to after years of a count the
  bench had to be written around. Deno marks the start and end instead.
- **`kit.testing` goes.** What it has of use is in `std.testing`, and nothing imports it.
  `kit.math.growth` stays.

Nothing is left open.

## What must change

In this order, since the last needs the rest:

1. BUG 410, which makes every cached run take about a second instead of 14 ms.
2. `try`, asserts, `skip`, `near` and `check`; then the tests that unwrap by hand, the `near`s and the
   printed skips brought into line.
3. `bench`, `testing.rounds()`, `strata bench`; `kit.testing` removed; the timing programs in `examples`
   made into benches where they fit.
4. Profiles, in the manifest and on the command line.
5. `kit/strata.toml`, the kits' tests and fixtures moved, the scripts shortened, and only then `kit`
   taken out of `tests/strata_suites.rs`. Kit tests that open `kit/...` or `tests/fixtures/...` by the
   folder they run in (18 files at most) need new paths; TOOLCHAIN.md's `env.file` serves the first kind.
   TOOLCHAIN.md also gives the synth kit a manifest, for its sounds: `strata test` in `kit` must still
   take that kit's tests in.
6. `expect_output` and `--update` removed, with their test in `tests/integration.rs`.

The formatter, the editor's support and `strata rails` have to know `bench` and `skip`. REFERENCE.md §11
and SPEC.md brought into line.

**Tests of the tests:** each message above, word for word; a `try` that fails with a `defer` pending
and `testing.alloc` in use; a skip after output and in a test that runs alone; a bench whose result
nothing uses takes longer than an empty round; a profile's count of what it left out.

## Left for later

- Two benches run turn and turn about, for a difference smaller than the machine's own noise.
- Failing an allocation at each place in turn, as Zig's `checkAllAllocationFailures` does.
- Inputs guided by which code they reach (fuzzing), as Go has. `check` is the start of it.

## Sources

- [Go's testing](https://pkg.go.dev/testing) and [`B.Loop`](https://go.dev/blog/testing-b-loop).
- [Swift Testing](https://developer.apple.com/documentation/testing.md).
- Rust: [tests that return errors](https://nrc.github.io/error-docs/rust-errors/testing.html),
  [where the error was](https://www.svix.com/blog/try-operator-error-locations-rust-tests/),
  [nextest's profiles](https://nexte.st/docs/configuration/).
- [pytest's markers](https://docs.pytest.org/en/8.3.x/example/markers.html),
  [Deno's bench](https://docs.deno.com/runtime/reference/cli/bench/).
- [Zig's allocation failures](https://jlucaso1.github.io/zig-docs-astro/modules/std/testing/checkAllAllocationFailures).
