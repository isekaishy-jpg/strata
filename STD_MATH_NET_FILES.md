# Math, Networking, Files and the System in the Standard Library

What `std` should hold beyond what bootstrapping needed (BOOTSTRAP_STD.md): the mathematical
functions kits keep writing for themselves, a promise that floating-point results are the same on
every machine, networking that reaches past this computer, files read and written in parts, and
the services of the system that every peer's standard library gives and Strata's does not
(randomness, precise sleeping, locks for readers, one-time setup, Ctrl-C, the user's folders) with
the text and slice helpers that go with them. This document says what Strata has today, what other
languages do, the design, the decisions, and the milestones that would build it.

## What it is for

- **Kits stop writing `std`'s functions.** Three kits have written `atan2` four times, two their
  own `acos`, three their own `lerp`: a function written privately in several places is one `std`
  lacks.
- **The same program gives the same numbers everywhere.** A replay, a lockstep game, a
  compile-time table and a test's expected output all depend on a float computed on one machine
  being bit for bit the float computed on another.
- **Programs talk to other machines.** Today `std.net` can reach only this computer.
- **Files too large to hold, or written as a program runs.** Today `std.fs` reads and writes whole
  files.
- **What only the system can give.** A standard library is where a program gets what Windows
  alone provides; kits then build formats and algorithms on it. Six such services are missing, and
  two kits already show the gaps (below).

## What Strata has today

Read from `std/`, `src/` and `rails/` on 2026-12-17.

**Math.** `std.math` has `sqrt`, `floor`, `ceil`, `round`, `sin`, `cos`, `tan`, `exp`, `ln` and
`pow_f64`, each again for `f32`; `abs`, `min`, `max` and `clamp`; `pow_i64`, `gcd`, `popcnt`, `ctz`,
`clz`; float bits; checked arithmetic; `PI`, `TAU`, `E`, `LN2`. There is no inverse trigonometry,
no hyperbolic function, no `log2` or `log10`, no `hypot`, no test for NaN or infinity, and `trunc`,
`inf_f64` and `nan_f64` are private.

Private copies in kits: `atan2` in `kit/anim/math.str`, `kit/synth/core.str`, `kit/vector/path.str`
and `kit/vector/raster.str`; `acos` in `kit/anim/math.str` and `kit/vector/path.str`; `lerp` in
`kit/procgen/noise.str`, `kit/synth/core.str` and `kit/audio/tween.str`.

**Measured against the Windows C runtime (`msvcrt.dll`).** The error of each result is in *ulps*,
units in the last place: 0.5 is the best a rounded result can be, below 1 is *faithful* (the result
is one of the two floats either side of the exact value). 4000 random inputs a function (`sin` and
`cos` on [-10, 10], `exp` on [-700, 700] and [-2, 2], `ln` on its results and on [0.5, 1.5], `pow`
with a base in (0, 50] and an exponent in [-80, 80]), against exact values computed to 80 digits
with Python's `decimal`. Time is a call's average over 10 million.

| Function | `std` worst | `std` not correctly rounded | C runtime worst | `std` time | C runtime time |
|---|---|---|---|---|---|
| `sin` | 1.22 ulp | 16% | 0.72 ulp | 25 ns | 9 ns |
| `cos` | 1.26 ulp | 16% | 0.67 ulp | — | — |
| `exp` | 3.46 ulp | 59% | 0.53 ulp | 56 ns | 10 ns |
| `ln` | 3.26 ulp | 37% | 0.58 ulp | 31 ns | 7 ns |
| `pow_f64` | **492 ulp** | 96% more than 1 ulp off | 0.5 ulp | 119 ns | 34 ns |
| `sin_f32` | 1.25 ulp | 23% | | | |
| `exp_f32` | 0.86 ulp | 10% | | | |
| `ln_f32` | 0.57 ulp | 2% | | | |

`exp` sums 14 terms of a Taylor series and `ln` 9 of another, each term rounding, which is where
their 3 ulps come from; `pow_f64` is `exp(y * ln x)`, which multiplies `ln`'s error by `y * ln x`,
up to about 300 here. The documentation promises "~1e-15" for `exp` and `ln`, which they keep (3.5
ulps is under 8e-16); `pow_f64` promises nothing.

**The results are already the same on every machine,** by how Strata is built, though nothing
states it or tests it:

- IEEE 754 fixes the result of `+`, `-`, `*`, `/` and square root to the bit: the exact answer,
  rounded. Every function in `std.math` is written in Strata from those operations; none calls the
  C runtime, whose results differ from version to version.
- The backend emits no fused multiply-add and none of the approximate instructions (`rcpss`,
  `rsqrtss`, `rcpps`, `rsqrtps`), whose results differ between Intel's and AMD's processors; the
  optimizer has no pass that reassociates floating-point arithmetic or vectorises a loop, and it
  folds constants with the same IEEE operations, an `f32` in `f32` (`src/opt.rs`, lines 688 and
  925).
- The compile-time interpreter runs the same IR, rounding an `f32` as the machine does
  (`src/comptime/interp.rs:475`), so a table computed when compiling holds the bits the program
  would compute running.

**Networking.** `std.net` is Winsock: `init` and `cleanup`; TCP through `tcp_listen(port)`,
`tcp_connect_loopback(port)`, `Socket.accept`, `send`, `recv`, `local_port` and `close`; UDP through
`udp_bind(port)`, `send_to`, `recv_from` and `ipv4_addr`. Everything is IPv4. Listening and binding
are on 127.0.0.1 only, so nothing on another machine can connect, and the only connect is to
127.0.0.1. There is no name lookup, no time limit on anything, `send` may send part of what it is
given, and every failure of a call is one error (`ConnectFailed`, `RecvFailed`): a refused
connection cannot be told from an unreachable host. `std.iocp` wraps completion ports for handles
in general.

The kits parse DNS, HTTP and WebSocket messages (`kit.net.dns`, `http`, `ws`) but nothing in Strata
carries them to another machine; `kit.net.https` reaches the web only through WinHTTP. Users of
`std.net`: `examples/http_server.str`, and `kit.net.https`'s tests.

**Files.** `std.fs` reads and writes whole files (`read_file`, `write_file`, `append_file`,
`read_lines`), with folders, walking, copying and renaming. BOOTSTRAP_STD.md held back "a file
opened for reading in parts and seeking" until rails' exact engine, which emulates a program's
files, was ported. It is now: the engine emulates `CreateFileW`, `ReadFile`, `WriteFile`,
`SetFilePointerEx`, `GetFileSizeEx` and `FlushFileBuffers` (`rails/src/exact/shims.rs:432`), though
not `SetEndOfFile`. `std.io` has a `Writer` interface (`write_str`) but no reader: standard input is
read through `io.read`, `read_all`, `read_exact` and `read_line`, which nothing else shares.

Rails' exact engine emulates no socket call: a program using `std.net` ends an exact run at its
first, naming it ("Any other call ends the run").

**The system.**

- **Randomness.** Nothing in `std` or the kits asks Windows for random bytes. `rand.Rng` starts
  from a seed the program gives. So `kit/text/uuid.str`'s `v4(rng)` makes the same "unique"
  identifiers in any two programs seeded alike, and `kit/crypto`'s keys are made from seeds the
  caller has no secure way to get.
- **Sleeping.** `time.sleep_ms` calls `Sleep`, which wakes on the system's timer tick, 15.6 ms by
  default: asking for 1 ms may wait 15. A game pacing its frames, or anything waiting a few
  milliseconds, cannot use it.
- **Locks.** `std.sync` has `Mutex` (an SRW lock, taken only exclusively), `Cond`, `Event` and
  `Semaphore`. There is no lock many readers can share, and nothing that runs a setup once when
  several threads may ask for it first. `kit/jobs` has its own `WaitGroup`.
- **Ctrl-C.** Nothing calls `SetConsoleCtrlHandler`: Ctrl-C, Ctrl-Break or closing the console
  ends a program without warning, so a server cannot stop cleanly and a tool cannot finish writing
  what it was writing (`kit/fs/save` exists so that a crash does not lose a file).
- **The user's folders.** `std` knows the temporary folder (`fs.temp_dir`) and the working one,
  but not the user's home, roaming and local application data, or Saved Games. A game's saves and
  settings belong there; `kit/fs/save` must be given its folder by the program.
- **Text and slices.** `std.str` has no `join` (only `path.join` exists) and no `repeat`; for
  slices of any type, `std.algo` has the searches, `reverse` and the counts, but no `contains`,
  `index_of`, `eq`, `fill`, `dedup` or `rotate`. Generic equality is there to build them on:
  `reflect.eq[T]`.

Rails' exact engine emulates `Sleep`, `WaitForSingleObject`, `QueryPerformanceCounter` and the
exclusive SRW lock (`rails/src/exact/threads.rs`, `shims.rs`), but none of the calls these six
would add.

## What other languages do

**Determinism of floating-point functions.**

- **Java** has both: `StrictMath` must give exactly the results of fdlibm's algorithms on every
  machine, and `Math` may use faster code that is within 1 ulp. Since Java 17 (JEP 306) all
  arithmetic is strict, the looser mode having stopped paying for itself.
- **Rust**'s `f64::sin` and its kin call the platform's C library; its documentation says their
  precision is not deterministic, differing by platform and version. The `libm` crate, a port of
  musl's, is what Rust programs use when they need reproducible results.
- **Go** writes its `math` package in Go, but its specification lets the compiler fuse `x*y + z`
  into one operation where a processor has one, so a result may differ by architecture; an
  explicit conversion, `float64(x*y)`, prevents it.
- **C23** reserves names beginning with `cr_` (`cr_exp`, `cr_sin`) for correctly rounded functions,
  the one level of accuracy every implementation can agree on bit for bit. The CORE-MATH project
  writes them; glibc has taken some.
- **Games** that run in lockstep (strategy games, fighting games with rollback) send only inputs
  and rely on every machine simulating identically. Glenn Fiedler's survey of the problem names
  the causes: compilers fusing and reordering, different math libraries, x87's extended precision,
  and approximate instructions. Strata has none of them.

**Accurate and fast functions.** Arm's optimized-routines, which musl uses, compute `exp`, `log`
and `pow` from tables of 128 entries with errors of about 0.52 ulp, without fused multiply-add,
faster than series; `pow` keeps `log`'s result in two doubles so that its error is not multiplied.
fdlibm's `sin` and `cos` kernels are under 1 ulp.

**Networking.**

- **Rust**: `TcpStream::connect` takes anything that resolves to addresses and tries each in turn
  until one connects; `connect_timeout` takes one address and a limit; `set_read_timeout`,
  `set_nodelay`, `shutdown`, `peer_addr`. Trying in turn makes a broken IPv6 route cost the whole
  wait, and enough programs need better that crates (`happy-eyeballs`) and drivers (MongoDB's)
  race the addresses themselves.
- **Go**: `net.Dial("tcp", "host:port")` resolves and connects; a `Dialer` has a time limit and
  races IPv6 and IPv4 ("Happy Eyeballs", RFC 8305), starting the other after 300 ms; a connection
  has deadlines. RFC 8305 recommends 250 ms between attempts; curl and browsers race too.
- **Windows' own pitfalls**, which a library should hide: Microsoft's documentation says that when
  a blocking receive times out under `SO_RCVTIMEO`, the connection is in an indeterminate state and
  should be closed; `WSAPoll` did not report a
  failed connection before Windows 10 version 2004; a UDP socket fails its next receive with
  `WSAECONNRESET` when an earlier datagram was refused, unless `SIO_UDP_CONNRESET` is turned off;
  an IPv6 socket accepts only IPv6 unless `IPV6_V6ONLY` is turned off.

**Files.** Rust's `File` and Go's `os.File` open with a set of options, read into a caller's buffer
(0 at the end), write, seek, set their length and sync; both are a reader and a writer. Rust opens
files on Windows shared for reading, writing and deleting, so another program can read a log being
written. Go shares reading and writing only: sharing deleting by default was proposed, Microsoft's
engineers recommending it, and not taken (Go issue 32088).

**Readers.** Rust's `Read::read` returns a count or an `io::Error` with each call. Zig's reader
since 0.15 fails with one error, `ReadFailed`, and keeps the cause in the reader, so that the error
every caller handles stays small and the detail is there for the caller that wants it.

**The system.**

- **Randomness from the system**: Go's `crypto/rand`, Zig's `std.crypto.random`, Odin's
  `core:crypto`; Rust's standard library and its `getrandom` crate call Windows' `ProcessPrng`.
- **Sleeping**: Rust's `thread::sleep` on Windows uses a high-resolution waitable timer where
  Windows has one (version 1803 on), falling back to `Sleep`.
- **Locks for readers and one-time setup**: Go's `sync.RWMutex` and `sync.Once`; Rust's `RwLock`,
  `Once` and `OnceLock`; Zig's `Thread.RwLock` and `Thread.Once`. Windows gives both: the SRW
  lock's shared mode, and `InitOnceBeginInitialize` with `InitOnceComplete`, which suit a language
  without closures, the caller doing the setup between the two.
- **Ctrl-C**: Go's `os/signal`; Rust leaves it to the `ctrlc` crate. On Windows the handler runs
  on a thread the system makes; for a closed console the process ends when the handler returns or
  after 5 seconds, and a log-off or a shutdown allows less. A console program that has loaded
  `user32.dll` or `gdi32.dll` is not told of a log-off or a shutdown at all: a window is told
  instead. Tools that stop cleanly commonly take a first Ctrl-C to stop and a second to stop at
  once (the Rust CLI book, and many in Go and Rust).
- **The user's folders**: Go's `os.UserHomeDir`, `UserConfigDir` and `UserCacheDir`; Zig's
  `fs.getAppDataDir`; on Windows, `SHGetKnownFolderPath`.
- **Slices**: Go's `slices` package (`Contains`, `Index`, `Equal`, `Compact`, …), Rust's slice
  methods; `strings.Join` and `str::join`.
- **Hashing keys an attacker chooses**: since the hash-flooding attacks shown in 2011, Rust seeds
  its maps' hashing at random for each run, so nobody can send keys that all collide; Go
  randomises it too, and the order a map is walked in. A seed is not enough for a weak hash:
  Aumasson, Bernstein and Boßlet made keys collide whatever the seed (2012) and proposed SipHash, a
  keyed hash, which Rust took.

What they learned:

1. **Determinism comes from doing the same operations in the same order,** not from accuracy. A
   library that is 1 ulp off is reproducible if every machine runs it the same way; a correctly
   rounded one is needed only to agree with *other* libraries.
2. **What breaks it is the compiler and the platform's library,** not floating point.
3. **Tables beat series** for `exp`, `log` and `pow`, in accuracy and in speed.
4. **Resolving a name and racing its addresses is what a caller wants,** with a time limit over
   all of it; trying them one at a time lets a broken route spend the whole limit.
5. **Time limits are better made by waiting for a socket to be ready** than by the socket options,
   which on Windows spoil the socket.
6. **What the system alone gives belongs in the standard library,** each runtime overriding
   Windows' defaults once (the timer tick, a console closing without warning) so that programs
   need not each learn them.
7. **Randomised hashing and reproducible order pull apart**: the languages that defend their maps
   gave up a map's order being the same from run to run.

## The design

### One promise: the same bits everywhere

SPEC.md states it:

> Every floating-point operation and every function in `std.math` gives the same bits on every
> machine Strata runs on, in a normal build and in a `--debug` build, and when evaluated while
> compiling.

What keeps the promise, each rule checked by a test:

1. **No function chooses its code by the processor.** `std.cpu` may pick a path for speed
   elsewhere, never for a floating-point result.
2. **No fusing.** The backend never turns `a*b + c` into a fused multiply-add. `math.fma` is a
   function of its own and may use the instruction, IEEE 754 fixing its result exactly.
3. **No approximate instructions, and no calls to the C runtime or the system for a
   floating-point result.**
4. **No reassociation or vectorisation of floating-point arithmetic by the optimizer.**
5. **A new target keeps the same rules,** an Arm compiler fusing by default.

The test: for each function, a fixed generator makes several thousand inputs, and the test hashes
the bits of the results into one 64-bit digest, kept in the test beside the function; a handful of
hard and special inputs are checked one by one. The same test runs in a normal build, in `--debug`,
and on values computed while compiling (module `let`s), so a change anywhere in the chain that
moves one bit fails it. Digests keep the test small: the expected results are not written out.
A backend test checks that no fused or approximate instruction is emitted.

The promise holds across versions of Strata unless a change is made to fix accuracy, named as such
in the Progress Log (decision 3): a replay recorded with one version plays back with the next.

### Accurate to within 1 ulp

- **Every function is faithful**: under 1 ulp from the exact result. `sqrt`, `floor`, `ceil`,
  `round`, `trunc`, `fma`, `copysign`, `fmod` and the conversions are exact. Special values follow
  C's Annex F (`atan2(±0, -0)` is ±π, `pow(1, NaN)` is 1, as `pow_f64` already does).
- **Not correctly rounded** (decision 2): correct rounding costs speed and code for every function
  and is needed only to agree with another library. `cr_` versions can be added beside the others
  if a program must match one.
- **`exp`, `ln` and `pow_f64` rewritten** from tables as Arm's are, the tables computed when
  compiling (M298), not pasted in; `pow` keeping `ln`'s result in two doubles. `sin` and `cos`
  brought under 1 ulp. Each measured before and after, against the C runtime, for accuracy and
  time, as BOOTSTRAP_STD.md measured `std`'s speed.
- **`f32` functions computed in `f64` and rounded once**, which makes them correctly rounded but
  for rare inputs, and cheap.
- **Accuracy is measured by a tool,** `tools/math_ulp.py`, against Python's `decimal` at 80
  digits: the suites hold the digests and the hard cases, not tables of exact values.
- `fast_` versions of the functions hot loops call most (decision 4): `fast_sin`, `fast_cos`,
  `fast_tan`, `fast_exp`, `fast_ln`, `fast_pow`, `fast_atan`, `fast_atan2` and their `f32` forms,
  without the second double that makes the accurate ones exact to the last bit, the `f32` forms
  worked out in `f32`, each documenting its error and range, and deterministic all the same.

### The functions added

For `f64`, and for `f32` with `_f32`, as `std.math` names them now:

- **Inverse trigonometry**: `asin`, `acos`, `atan`, `atan2`.
- **Hyperbolic**: `sinh`, `cosh`, `tanh`, `asinh`, `acosh`, `atanh`.
- **Exponents and logarithms**: `exp2`, `expm1`, `log2`, `log10`, `log1p`, `cbrt`, `hypot`.
- **Parts of a float**: `trunc` made public, `fmod` (C's, with the sign of the first argument),
  `copysign`, `fma`, `frexp`, `ldexp`.
- **Classes**: `is_nan`, `is_inf`, `is_finite`, `sign_bit`.
- **`lerp(a, b, t)`**, exact at both ends: `a` when `t` is 0, `b` when `t` is 1.
- **Constants**: `INF`, `NAN`, `EPSILON`, `MAX`, `MIN_POSITIVE`, and their `_F32` forms.

For integers, generic over the widths as checked arithmetic is:

- **Saturating** `sat_add`, `sat_sub`, `sat_mul`, stopping at the type's limits.
- **Division rounding down**, `div_floor` and `mod_floor`, whose remainder takes the divisor's sign:
  what a grid of tiles with negative coordinates needs, which `/` and `%` (rounding toward zero)
  get wrong.
- `isqrt`, `ilog2`, `next_pow2`, and `mul_wide` (the 128-bit product of two `u64`s, as two
  words).

### Networking

In `std.net`, beside what is there, which stays as it is:

- **Addresses**: `Addr`, an IPv4 or IPv6 address and a port (an IPv6 one with its scope);
  `parse_addr("10.0.0.1:80")` and `parse_addr("[::1]:80")` giving `?Addr`; `Addr.write_to` a
  `Writer`; `any_v4(port)`, `any_v6(port)`, `loopback_v4(port)`, `loopback_v6(port)`.
- **Resolving**: `resolve(host, port, arena) -> []Addr ! NetErr`, through `GetAddrInfoW`, the name
  in UTF-16 as `std.fs` passes paths, in the order the system prefers. It blocks, with no time
  limit of its own, as the system call does.
- **Connecting**: `connect(addr, limit_ms) -> Socket ! NetErr`, connecting without blocking and
  waiting with `select` up to the limit (not `WSAPoll`, for older Windows 10); `dial(host, port,
  limit_ms)` resolving and racing the addresses, interleaved by family, a new attempt started
  every 250 ms while none has connected, the first to connect kept and the others closed, all
  within the one limit (decision 5).
- **Listening**: `listen(addr, backlog) -> Socket ! NetErr`; listening on `any_v6` accepts IPv4
  too, an IPv4 peer's address given as IPv4, not in IPv6's mapped form; `any_v4` stays IPv4 only
  (decision 6).
- **A connection**: `send_all`; `recv` as now, an empty result when the other end has closed;
  `recv_within(buf, limit_ms) -> ?str ! NetErr`, null when time ran out, made by waiting for the
  socket to be ready so that the socket stays usable (decision 7); `set_nodelay` (games and
  anything interactive turn off Nagle's delay); `shutdown_send`; `local_addr`, `peer_addr`;
  `write_str`, so a socket is a `Writer`, and `read_some`, so it is a `Reader`.
- **UDP**: `bind(addr)`; `send_to` and `recv_from` with an `Addr`; `recv_within`;
  `set_broadcast`; `SIO_UDP_CONNRESET` turned off when a socket is bound, so that one refused
  datagram does not fail the next receive.
- **Waiting on many**: `poll(watches, limit_ms)`, through `WSAPoll`, for a server or a game loop
  watching several sockets at once without a thread each.
- **Errors told apart**: `NetErr` gains `NotFound` (no such host), `Refused`, `TimedOut`, `Reset`,
  `Unreachable` and `AddrInUse`.
- **Winsock started on first use**, once, so `init` is needed no longer; `init` and `cleanup` stay
  and still work.
- **Not in `std`**: TLS over a socket, HTTP and DNS's wire format stay in kits; `kit.net.https`
  stays for the web. Rails' exact engine gets no emulated network: a program using sockets is
  checked by rails' other checks.

### Files and readers

In `std.fs`:

- **`open(path, how: Open) -> File ! FsErr`**, where `Open` is `Read` (an existing file),
  `Write` (made, or emptied), `Append` (made if missing, every write at the end), `Update` (an
  existing file, read and written, kept) or `CreateNew` (failing if the file exists: a lock file,
  or output that must not overwrite).
- **Shared**: a file is opened shared for reading, writing and deleting, as Rust opens it, so a
  log being written can be read, renamed or deleted by another program (decision 9).
- **`File`**: `read(buf) -> i64 ! FsErr` (0 at the end), `write(data) -> void ! FsErr` (all of it
  or an error), `seek(offset, from: Seek) -> i64 ! FsErr` from the start, the current position or
  the end, `position`, `size`, `set_size`, `sync`, `close`.
- **A `File` is a `Writer` and a `Reader`**: `write_str` returns how much it wrote, and a failure
  is kept in the `File` for the program to look at once it has flushed, as Go's `bufio` keeps the
  first error; `read_some` fails with `io.IoErr.Failed`, its `FsErr` kept in the `File`.
- **`FsErr` gains `NotFound`, `AlreadyExists` and `Denied`,** told apart where `OpenFailed` is
  all of them today.

In `std.io`:

- **`Reader`**, an interface beside `Writer`: `fn read_some(self, buf: []u8) -> i64 ! IoErr`,
  reading what is there up to the buffer's length, 0 at the end; `IoErr` is `Failed`, the cause
  kept in the reader (decision 8). A `File`, a `Socket` and standard input are readers. The method
  is `read_some`, not `read`, so that `File.read` and `Socket.recv` keep their own error types.
- **`io.Lines`** over any `Reader` with a buffer the program gives: `read_line(arena) -> ?str`, so
  that a file, a socket and standard input are read by lines the same way. Standard input's own
  functions stay.

Rails' copies of `fs.str` and `io.str` take the same declarations, and its exact engine gains
`SetEndOfFile` and whatever else the tests show it lacks.

### The system

**Randomness from the system**, in `std.rand`:

- `fill_secure(buf: []u8)` and `secure_u64()`, through `ProcessPrng` in `bcryptprimitives.dll`,
  which cannot fail; good enough for keys, identifiers and seeding.
- `Rng.from_os()`, an `Rng` seeded from them.
- `Rng` stays a generator that gives the same numbers from the same seed, and nothing seeds one
  behind the program's back: what a program does with the same seed it does again.
- Rails' exact engine gives the host's random bytes, and fixed ones under `--isolate`, as it does
  for the clock.

**Precise sleeping**, in `std.time`:

- `sleep_ns(ns)` and `sleep_until(deadline_ns)`, a deadline on `now_ns`'s clock, so that a loop
  pacing frames sleeps to the next frame's time and does not drift by its own work.
- Through a high-resolution waitable timer, made once for each thread that sleeps; where Windows
  has none, `Sleep`.
- `sleep_ms` keeps its name and goes through the same timer, so it becomes precise too.
- Not by `timeBeginPeriod`, which changes the timer tick for the whole system and costs power.
- A sleep wakes at its deadline or after; `std` does not spin to be closer.

**Locks for readers and one-time setup**, in `std.sync`:

- `RwLock`: `lock_read`, `try_lock_read`, `unlock_read` beside `lock`, `try_lock`, `unlock`,
  through the SRW lock `Mutex` already uses, in its shared mode as well. Taken by one thread twice
  it is not re-entrant, as `Mutex` is not, and the documentation says so.
- `Once`, without closures, the caller doing the setup between two calls: `Once.begin()` is true
  for the one thread that must set up and makes the others wait; that thread calls `finish()`, or
  `fail()` to let the next caller try again; `is_done()` asks without waiting. Through
  `InitOnceBeginInitialize` and `InitOnceComplete`.
- `WaitGroup` stays in `kit/jobs`, where the pool it serves is.

**Ctrl-C and the console closing**, in `std.sys`:

- `Interrupt = CtrlC | CtrlBreak | Close | Logoff | Shutdown`.
- `watch_interrupts()` installs `std`'s handler once. The handler, on the system's thread, only
  records what happened and sets an `Event`: `interrupted() -> ?Interrupt` for a loop that looks
  each time round, `wait_interrupt(limit_ms) -> ?Interrupt` for a thread that waits.
- **Ctrl-C and Ctrl-Break** are taken as handled: the program carries on, and stops when it has
  cleaned up. A second one ends it at once, for a program stuck cleaning up (decision 11).
- **The console closing, logging off and shutting down** cannot be refused: the handler holds
  until the program calls `interrupt_handled()`, or until the time Windows allows runs out (5
  seconds for a closing console, less for a log-off or a shutdown), so that what the program was
  writing is written. Windows tells a program that has loaded `user32.dll` or `gdi32.dll` of
  neither a log-off nor a shutdown: one with a window hears of them through it (`WM_ENDSESSION`),
  for `kit/window` to pass on.
- A program that does not call `watch_interrupts` ends as it does today. A window's own close
  button is `kit/window`'s, not this.

**The user's folders**, in `std.env`:

- `home_dir`, `config_dir` (roaming application data), `cache_dir` (local application data) and
  `saved_games_dir`, each `(arena) -> str ! EnvErr`, through `SHGetKnownFolderPath`, the text
  turned from UTF-16 and the system's copy freed.
- The program adds its own folder's name and makes it (`fs.mkdir_all`); `std` makes nothing.

**Text and slices**:

- `str.join(parts, sep, alloc) -> str` and `str.repeat(s, n, alloc) -> str`.
- In `std.algo`, for a slice of any type, comparing elements with `reflect.eq[T]` so that a record
  compares as `==` compares it: `contains(items, x) -> bool`, `index_of(items, x) -> ?i64`,
  `eq(a, b) -> bool`, `fill(items, x)`, `dedup(items) -> i64` (adjacent equal elements removed in
  place, the new length returned, as Go's `Compact`), `rotate_left(items, k)`.

**Maps whose keys come from outside** (decision 12):

- Maps keep hashing without a seed by default, so a map is walked in the same order on every run
  and every machine, which the promise of the same results relies on.
- `HashMap`, `HashSet`, `StrMap` and `StrSet` gain `new_seeded(alloc, initial_cap)`, hashing with
  SipHash-2-4 (already `hash.siphash24`) under a key from `rand.secure_u64()`, for a server whose
  keys come from the network: an attacker cannot make them collide, and the order changes from run
  to run, said where the constructor is documented. Generic keys need a keyed hash over a type's
  plan, beside `reflect.hash[T]`.

### What does not change

- No construct is added to the language.
- Every function keeps its name and what it does. The results of `exp`, `ln`, `pow_f64`, `sin` and
  `cos` (and their `f32` forms) change in their last bits, once, when they are made accurate; the
  promise is pinned after that, so that the change is the one before it. `sleep_ms` waits as long
  as it is asked to, where it waited up to a tick longer.
- The kits' private copies are theirs to replace; `kit/anim`, `kit/synth` and `kit/vector` are
  others' work in progress. `kit/text/uuid` and `kit/crypto` can take their randomness from
  `rand.fill_secure` once it exists.

## Decisions

Taken on 2026-12-17: the first with the user, the others from the research above, as the user
asked.

1. **The same bits everywhere**: SPEC.md states it, the rules above keep it, and digests test it.
2. **Faithful, not correctly rounded**: every function within 1 ulp. One implementation in Strata
   is already the same everywhere, so correct rounding would buy only agreement with other
   libraries, for a slow path of extra precision in every function, as CORE-MATH's have; Arm's
   tables reach about 0.51 ulp without fused multiply-add. Decision 3 leaves the door open:
   rounding correctly later is a change made for accuracy.
3. **Results kept across versions,** changed only to fix accuracy, and then named in the Progress
   Log. Frozen for ever, as Java's `StrictMath` is, would keep today's 3-ulp `exp`; free to change
   would break a replay recorded with an earlier version.
4. **`fast_` versions beside the accurate ones** (changed by the user on 2026-12-17; research had
   proposed none, from what Java's two sets, `Math` and `StrictMath`, cost it). The accurate
   function keeps the plain name and stays the default; `fast_sin`, `fast_cos`, `fast_tan`,
   `fast_exp`, `fast_ln`, `fast_pow`, `fast_atan` and `fast_atan2`, each again for `f32`, trade
   accuracy for speed in the hot loops of games and audio, each documenting its error and the
   range it holds it in. They keep the promise of decision 1: written in Strata from the same
   operations, they give the same bits everywhere too, and are in the digests.
5. **`dial` races the addresses** (changed from trying each in turn): RFC 8305's way, as Go, curl
   and browsers do, interleaved by family, a new attempt every 250 ms while none has connected,
   the first to connect kept, all within the one limit. The connecting without blocking and the
   `select` that the time limit needs already make the race cheap.
6. **Listening on `any_v6` accepts IPv4 too,** as Go's listeners do, an IPv4 peer given as IPv4;
   `any_v4` stays IPv4 only.
7. **Time limits by waiting for a socket to be ready,** never `SO_RCVTIMEO` or `SO_SNDTIMEO`,
   after which Microsoft says a connection should be closed.
8. **`io.Reader` returns an error union with one error** (changed from a count, negative on a
   failure): `read_some(buf) -> i64 ! IoErr`, the cause kept in the reader, as Zig's reader has
   it. Strata makes an error union hard to ignore (Wave 35); a negative count is easy to. `Writer`
   stays as it is.
9. **Files opened shared** for reading, writing and deleting, as Rust opens them and as
   Microsoft's engineers advised Go to; `std.fs`'s whole-file functions keep their own modes.
10. **Each service in the module of its kind**, as Go's and Rust's are spread: randomness in
    `std.rand`, sleeping in `std.time`, locks in `std.sync`, interrupts in `std.sys`, folders in
    `std.env`.
11. **A second Ctrl-C ends a program at once,** the first having been taken as handled: the
    convention of tools that stop cleanly, so that a program stuck cleaning up can still be
    stopped.
12. **Maps unseeded by default; seeded maps on request,** with SipHash-2-4 under a random key,
    since seeding a weak hash is not enough. The default stays unseeded because a map walked in
    the same order on every run is what a compiler's output and a replay rely on; Rust and Go,
    serving the web first, chose the other way.

## Milestones

In ROADMAP.md, as the user grouped them (2026-12-17): Wave 59 holds M353 to M355 and its kit,
fixed-point numbers (M356); Wave 60 holds M357 and M358 and its kit, messages over a stream
(M359); Wave 61 holds M360 and M361 and its kit, a steady game loop (M362).

1. **M353: The same bits everywhere** (`std/math.str`, `src/codegen/`, `tests/`, SPEC.md): the promise
   and its rules in SPEC.md; a digest for every function in normal, `--debug` and compile-time
   evaluation; a backend test that no fused or approximate instruction is emitted.
2. **M354: Accurate and fast math** (`std/math.str`, `tools/math_ulp.py`): `exp`, `ln` and `pow_f64` from
   tables computed when compiling, `sin` and `cos` under 1 ulp, the `f32` functions through `f64`;
   measured against the C runtime before and after; the digests changed once.
3. **M355: The missing math** (`std/math.str`): inverse trigonometry, hyperbolic functions, the
   exponents and logarithms, the parts and classes of a float, `lerp`, the constants, and the
   integer functions, each faithful and in the digests.
4. **M357: Networking** (`std/net.str`): addresses for IPv4 and IPv6, resolving, connecting and dialling
   with a time limit, listening on any address, `send_all`, `recv_within`, `set_nodelay`,
   shutting down, UDP's fixes, `poll`, errors told apart, Winsock started on first use.
5. **M358: Files and readers** (`std/fs.str`, `std/io.str`, `rails/std/`, `rails/src/exact/`): `File`
   with its modes, sharing and operations, `io.Reader` and `io.Lines`, `FsErr`'s new errors.
6. **M360: The system's services** (`std/rand.str`, `std/time.str`, `std/sync.str`, `std/sys.str`,
   `std/env.str`, `rails/std/`, `rails/src/exact/`): randomness from the system, precise sleeping,
   `RwLock` and `Once`, Ctrl-C and the console closing, the user's folders; rails' exact engine
   emulating each call they add.
7. **M361: Text, slices and seeded maps** (`std/str.str`, `std/algo.str`, `std/map.str`, `std/set.str`,
   `std/reflect.str`): `join`, `repeat`, the slice helpers on `reflect.eq`, `new_seeded` and the
   keyed hash it needs.

## Sources

- Java: the `StrictMath` and `Math` documentation; JEP 306, "Restore Always-Strict Floating-Point
  Semantics".
- Rust: the `f64` documentation on precision; the `libm` crate; `std::net::TcpStream` and
  `std::fs::OpenOptions` (its Windows share mode).
- Go: the specification on floating-point fusion; `net.Dialer` (`FallbackDelay`).
- C23's reserved `cr_` names; the CORE-MATH project (core-math.gitlabpages.inria.fr).
- Arm's optimized-routines (`math/exp.c`, `log.c`, `pow.c`), as in musl; fdlibm's `k_sin.c` and
  `k_cos.c`.
- Glenn Fiedler, "Floating Point Determinism" (gafferongames.com).
- RFC 8305, "Happy Eyeballs Version 2".
- Microsoft's documentation: `setsockopt` (`SO_RCVTIMEO`), `WSAPoll`, `SIO_UDP_CONNRESET`,
  `IPV6_V6ONLY`, `GetAddrInfoW`; `ProcessPrng`; `CreateWaitableTimerExW`
  (`CREATE_WAITABLE_TIMER_HIGH_RESOLUTION`); slim reader/writer locks; one-time initialization
  (`InitOnceBeginInitialize`); `SetConsoleCtrlHandler` and `HandlerRoutine`;
  `SHGetKnownFolderPath`.
- Go: `crypto/rand`, `sync` (`RWMutex`, `Once`), `os/signal`, `os.UserConfigDir`, `slices`, and
  its maps' random hash seed. Rust: `std::thread::sleep` on Windows, `RwLock`, `OnceLock`,
  `RandomState`, the `ctrlc` and `getrandom` crates. Zig: `std.crypto.random`, `Thread.RwLock`,
  `Thread.Once`, `fs.getAppDataDir`. Odin: `core:crypto`.
- For the decisions: Microsoft's "SOL_SOCKET Socket Options" (`SO_RCVTIMEO`) and `HandlerRoutine`
  (its timeouts, and `user32.dll` and `gdi32.dll`); Daniel Stenberg, "WSAPoll is broken"; Go
  issues 32088 and 34681 (`FILE_SHARE_DELETE`); Zig's `std.Io.Reader` and "Making it harder to
  swallow `error.Canceled`" (ziggit.dev); the Rust CLI book, "Signal handling"; Aumasson,
  Bernstein and Boßlet, "Hash-flooding DoS reloaded" (29C3, 2012); "Why does we still need
  StrictMath?" (core-libs-dev, 2022); Arm's optimized-routines `math/exp.c`, on the error without
  fused multiply-add.
- Measurements in this document: Strata 1.8.0 on Windows 10, against `msvcrt.dll`, 2026-12-17.
