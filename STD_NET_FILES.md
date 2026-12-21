# Networking, Files and the System in the Standard Library

What `std` should hold beyond what bootstrapping needed (ROADMAP.md, Waves 60 and 61): networking
that reaches past this computer, files read and written in parts, and the services of the system
that every peer's standard library gives and Strata's does not (randomness, precise sleeping,
locks for readers, one-time setup, Ctrl-C, the user's folders) with the text and slice helpers
that go with them. This document says what Strata has today, what other languages do, the
design, the decisions, and the milestones that would build it.

It is the part not yet built of `STD_MATH_NET_FILES.md` (2026-12-17), moved here word for word
on 2026-12-19 when that document was taken away. Its other part, math, was built as Wave 59 and
is designed again in `MATH.md`, which holds all of it now.

**Brought into line on 2026-12-21** with three designs made after it: TEXT.md (text and bytes are
two types), MAPS.md (the maps) and REFLECT.md (what a type's description is for). Where one of
them changes what is said here, the place says so. None of the milestones below is begun, so
nothing built stands in the way.

## What it is for

- **Programs talk to other machines.** Today `std.net` can reach only this computer.
- **Files too large to hold, or written as a program runs.** Today `std.fs` reads and writes whole
  files.
- **What only the system can give.** A standard library is where a program gets what Windows
  alone provides; kits then build formats and algorithms on it. Six such services are missing, and
  two kits already show the gaps (below).

## What Strata has today

Read from `std/`, `src/` and `rails/` on 2026-12-17.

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
`read_lines`), with folders, walking, copying and renaming. The bootstrapping design held back "a file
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

1. **Resolving a name and racing its addresses is what a caller wants,** with a time limit over
   all of it; trying them one at a time lets a broken route spend the whole limit.
2. **Time limits are better made by waiting for a socket to be ready** than by the socket options,
   which on Windows spoil the socket.
3. **What the system alone gives belongs in the standard library,** each runtime overriding
   Windows' defaults once (the timer tick, a console closing without warning) so that programs
   need not each learn them.
4. **Randomised hashing and reproducible order pull apart**: the languages that defend their maps
   gave up a map's order being the same from run to run.

## The design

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
  `recv_within(buf, limit_ms) -> ?[]u8 ! NetErr` (bytes, as what a socket carries is: TEXT.md),
  null when time ran out, made by waiting for the
  socket to be ready so that the socket stays usable (decision 7); `set_nodelay` (games and
  anything interactive turn off Nagle's delay); `shutdown_send`; `local_addr`, `peer_addr`;
  `write_some`, so a socket is a `Writer`, and `read_some`, so it is a `Reader`.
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
- **`File`**: `read(buf: []u8) -> i64 ! FsErr` (0 at the end), `write(data: []u8) -> void !
  FsErr` (all of it or an error), `seek(offset, from: Seek) -> i64 ! FsErr` from the start, the current position or
  the end, `position`, `size`, `set_size`, `sync`, `close`.
- **A `File` is a `Writer` and a `Reader`**: `write_some` returns how much it wrote, and a failure
  is kept in the `File` for the program to look at once it has flushed, as Go's `bufio` keeps the
  first error; `read_some` fails with `io.IoErr.Failed`, its `FsErr` kept in the `File`.
- **`FsErr` gains `NotFound`, `AlreadyExists` and `Denied`,** told apart where `OpenFailed` is
  all of them today.

In `std.io`:

- **`Writer`'s one method is `write_some(self, b: []u8) -> i64`** (TEXT.md), which writes what it
  can and says how much, named as `read_some` is and for the same reason: `File.write`, which
  writes all or fails, keeps its name. `write_str` is the text form, written once on the
  interface's name. What takes less than it was given must be asked again: `io.Buffered.flush`
  throws the count away today (BUGS.md, 393).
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
- In `std.algo`, for a slice of any type, comparing elements with `==`, which works on a value
  of a generic type and is written out by the compiler (REFLECT.md): `contains(items, x) -> bool`, `index_of(items, x) -> ?i64`,
  `eq(a, b) -> bool`, `fill(items, x)`, `dedup(items) -> i64` (adjacent equal elements removed in
  place, the new length returned, as Go's `Compact`), `rotate_left(items, k)`.

**Maps whose keys come from outside** (decision 12):

This part has given way to MAPS.md (its decision 8), which was made once a map's order no longer
came from its hash. What was decided here is under decision 12 below, as it was. What stands now:

- Every plain map (`HashMap`, `StrMap`, the sets) hashes under a key taken at random when the
  program starts, with SipHash-1-3, and is walked in the same order on every run all the same.
  `HashMap.new_fast` gives the quick hash, and turns keyed by itself if its searches grow long.
  There is no `new_seeded`.
- What that asks of this document's own work is unchanged: `rand.secure_u64()` (M360) is where
  the program's key comes from.
- The hash of a value of any type, and its keyed form, are `hash.of` in `std.hash`, written by
  the compiler (REFLECT.md), not a walk of a type's plan beside `reflect.hash[T]`.

### What does not change

- No construct is added to the language.
- Every function keeps its name and what it does. `sleep_ms` waits as long as it is asked to,
  where it waited up to a tick longer.
- `kit/text/uuid` and `kit/crypto` can take their randomness from `rand.fill_secure` once it
  exists.
- **What is not the same on every machine says so** in its documentation comment, as `MATH.md`
  asks of all of `std`: randomness from the system, a sleep's length, the user's folders. A
  map's order is no longer among them (MAPS.md).

## Decisions

Taken on 2026-12-17 from the research above, as the user asked. They keep the numbers they had:
1 to 4 were math's, and are in `MATH.md`.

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
   stayed as it was by this decision; TEXT.md has since made its one method `write_some`, over
   bytes.
9. **Files opened shared** for reading, writing and deleting, as Rust opens them and as
   Microsoft's engineers advised Go to; `std.fs`'s whole-file functions keep their own modes.
10. **Each service in the module of its kind**, as Go's and Rust's are spread: randomness in
    `std.rand`, sleeping in `std.time`, locks in `std.sync`, interrupts in `std.sys`, folders in
    `std.env`.
11. **A second Ctrl-C ends a program at once,** the first having been taken as handled: the
    convention of tools that stop cleanly, so that a program stuck cleaning up can still be
    stopped.
12. *(Given way, 2026-12-20, to MAPS.md, "Agreed", 8: every plain map is keyed and the quick
    hash is had by asking, since a map's order no longer comes from its hash. What follows is as
    it was decided.)* **Maps unseeded by default; seeded maps on request,** with SipHash-2-4 under a random key,
    since seeding a weak hash is not enough. The default stays unseeded because a map walked in
    the same order on every run is what a compiler's output and a replay rely on; Rust and Go,
    serving the web first, chose the other way.

## Milestones

In ROADMAP.md, as the user grouped them (2026-12-17): Wave 60 holds M357 and M358 and its kit,
messages over a stream (M359); Wave 61 holds M360 and M361 and its kit, a steady game loop
(M362).

1. **M357: Networking** (`std/net.str`): addresses for IPv4 and IPv6, resolving, connecting and dialling
   with a time limit, listening on any address, `send_all`, `recv_within`, `set_nodelay`,
   shutting down, UDP's fixes, `poll`, errors told apart, Winsock started on first use.
2. **M358: Files and readers** (`std/fs.str`, `std/io.str`, `rails/std/`, `rails/src/exact/`): `File`
   with its modes, sharing and operations, `io.Reader` and `io.Lines`, `FsErr`'s new errors.
3. **M360: The system's services** (`std/rand.str`, `std/time.str`, `std/sync.str`, `std/sys.str`,
   `std/env.str`, `rails/std/`, `rails/src/exact/`): randomness from the system, precise sleeping,
   `RwLock` and `Once`, Ctrl-C and the console closing, the user's folders; rails' exact engine
   emulating each call they add.
4. **M361: Text, slices and seeded maps** (`std/str.str`, `std/algo.str`, `std/map.str`, `std/set.str`,
   `std/reflect.str`): `join`, `repeat`, and the slice helpers, on `==`. Its seeded maps and
   their keyed hash are MAPS.md's and REFLECT.md's now, and are built with those.

## Sources

- Rust: `std::net::TcpStream` and `std::fs::OpenOptions` (its Windows share mode).
- Go: `net.Dialer` (`FallbackDelay`).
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
  Bernstein and Boßlet, "Hash-flooding DoS reloaded" (29C3, 2012).
