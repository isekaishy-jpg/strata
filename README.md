# Strata v1.7 — Native Windows x86_64 Systems Programming Language

**Strata** (`.str`) is a self-contained, native Windows x86_64 systems programming language hosted in Rust with **zero external Rust crates** and **zero external linker, assembler, or C runtime dependencies**.

It owns its entire toolchain stack end-to-end:
- Hand-written **lexer** (raw strings `r"..."`/`r#"..."#`, exact raw-byte `\xHH` escapes, UTF-8, scientific floats `1.5e-9`, octal `0o755`), **recursive-descent + Pratt parser**, and **bottom-up DAG module loader**
- **Type checker**, **generic monomorphizer** (with call-site type inference & **multi-bound generic interface constraints** `[T: A + B]`), **structural `interface` fat-pointer dynamic dispatch** (each method table is read-only data the linker fills in, and a call whose implementation the compiler can see is made directly), **compile-time reflection** (`type_name(T)`, `field_count`/`field_name`/`field_offset`/`field_size`), compile-time constant expression evaluator (`[N * 2 + 1]T`, `[val; N]`), and **exhaustiveness checker**
- **Typed CFG IR** + multi-pass **optimizer** (Tail-Call Optimization including `snode` siblings and `if`/`match` tails, Mem2Reg for every scalar width, Records Split into Fields, Constant/Branch Folding, Strength Reduction, Local Value Numbering / CSE & Copy Propagation, Cross-Block Single-Def Copy & Fixed-Point Constant Propagation, Loop-Invariant Code Motion, Alias-Aware Store-to-Load Forwarding & Dead-Store Elimination, Single- & Multi-Block Small-Function Inlining, CFG Jump Threading & Block Compaction, `match` Jump Tables, Binary Search & Tables of Values, Dead Code Elimination, Whole-Program Tree Shaking)
- Hand-written **x86_64 machine-code encoder** (GPRs, SSE2 `f32`/`f64` & 128-bit SIMD, VEX-encoded 256-bit AVX/AVX2 SIMD, hardware `popcnt`/`bsf`/`bsr`/`sqrtsd`, `lock xadd`/`lock cmpxchg`) + **register assignment from exact value lifetimes** (call-clobbered and argument registers for values not needed across a call, `RBX`/`RSI`/`RDI`/`R12`–`R15` + Windows x64 callee-saved `XMM6`–`XMM11` for the rest, every assignment checked independently) with compact frames, `[base + index * scale + disp]` addressing, and jump cleanup (2-byte jumps, branches threaded and inverted) + built-in **Intel-syntax x86_64 disassembler**
- Native **Windows PE32+ linker** (Console/GUI `.exe`, `.dll` Export Table, `.reloc` `DIR64` base relocations with full 64-bit ASLR `0x8160`, native Microsoft x64 SEH `.pdata`/`UNWIND_INFO` unwind tables in programs, DLLs, objects and linked programs alike), **AMD64 COFF `.obj` emitter, `.lib` static archiver (`strata ar`) & demand-driven multi-object/archive linker (`strata link`)**, `--debug` runtime bounds, null-pointer, integer-overflow and shift-amount checks, built-in **PE32+ binary inspector** (`strata inspect`), and zero-dependency **LSP 3.17 server** (`strata lsp`)

---

## Core Design Principles

1. **Bottom-Up Visibility Direction (`up`)**:
   - All declarations are module-local by default.
   - `up` lifts a symbol **strictly one stratum upward** to direct importers only (non-transitive unless explicitly re-lifted via `up use`).
   - Acyclic module imports and define-before-use within a module. A named `snode` groups functions at one declaration position so members can call one another in any order. Self-recursion and forward pointer/callback types are also supported.
2. **One Feature Per Concept (No C++ Sprawl)**:
   - Variables: `let` (immutable) / `var` (mutable)
   - Functions: single `fn` with type-scoped dotted methods (`fn Type.method(...)`), UFCS, function pointers, and **non-capturing** inline `fn(...)` literals (zero hidden heap allocation — pass an explicit `ctx: *T` pointer or a structural `interface` for stateful callbacks)
   - Types: single `type` (struct with optional default fields, `packed` struct, C overlay `union`, tagged union with unit-union casts/`==` and `s == Shape.Empty` against a variant with no values, fixed values and sizes for variants that carry nothing (`type Kind: u32 = | A = 1 | B = 7`, `Kind.from(n) -> ?Kind`), and such choices as lists (`Easing.count`, `e.name()`, `Easing.parse(s)`, `Easing.variants()`), structural `interface` fat pointers, alias, `distinct` types such as `type Meters = distinct f64` that keep their base's operators but do not mix with it, and C bit fields `flags: u32:3` laid out as Microsoft's compiler lays them out), `[val; N]` array repeat initializers, compile-time array lengths `[ROWS * COLS]T`, lightweight tuples `(A, B)` with destructuring `let (a, b) = ...`, and record alignment `align(N)`
   - Control flow: single `loop` (infinite, condition, `i in a..b`, `item in slice`, `i, item in slice`, `item in iterator` for any value with `fn next(self) -> ?T` (`std.iter.Iterator[T]`), with an array looped over through a slice of it, `arr[0..arr.len]`; labeled `'outer: loop` with `break`/`continue`), `match` statements & expressions (or-patterns, patterns inside variants `Wrap(Inner(v))`, inclusive ranges `0..=9` / `'a'..='z'`, `if` guard clauses), and `if`/`match` expressions whose branches can be blocks of statements ending in a value (`let n = if ready { let t = load(); t * 2 } else { 0 }`)
   - Integer arithmetic: overflow is a compile error where the compiler can work it out and stops a `--debug` build with the file and line; `+%`, `-%` and `*%` wrap on purpose. A shift amount (any integer type) must be from 0 to the width less one, checked the same way; `std.bits` has shifts that shift every bit out and single-instruction rotations
   - Resource cleanup: LIFO `defer` (unwinding cleanly across returns and labeled loop breaks), and `errdefer` for undoing earlier steps only when the function returns an error
   - Optional values: `?T` for a value that may be missing (a lookup that misses, an iterator's end, a pointer that may be absent), with `null` as its empty value; `*T` is never null and `?*T` is the pointer that may be, so a null dereference cannot be written. A check narrows a `?T` to its `T` (`if p == null { return }` and `p` is a `*T` after it), `match` takes one apart, and `?*T` costs no more than the pointer
   - Error handling: must-use `T ! E` error unions with `ok`/`err`/`try`/`catch` (silently ignoring `T ! E` is a compile error; opt out explicitly with `_ = call()`); bugs stop the program with the file and the line through `assert`, `panic(message)` and `unreachable()`
   - Compile-time evaluation: any Strata function may be called in a constant (`let CRC32_TABLE: [256]u32 = crc32_table()`), with loops, recursion, records, arrays, slices, generics and interface calls, and an error names the chain of calls that led to it; module-level `assert(cond)` is checked when compiling.
   - Value generics: a generic parameter bound by an integer type or `bool` takes a value (`type Ring[T, N: i64] = { items: [N]T }`, `fn sum[N: i64](a: [N]i64)`), read from an array's length when not written; `Ring[i64, 64]` and `Ring[i64, 128]` are different types.
   - Atomics: `std.atomic` `load`, `store`, `exchange`, `compare_exchange` and `fetch_add`/`sub`/`and`/`or`/`xor` on integers, pointers and optional pointers, with explicit orderings.
   - The processor: `std.cpu` `features()` says which extensions (SSE4.2, AVX2, AES-NI, AVX-512, …) the processor has and the system enables, read from `cpuid` once; `cycles()` reads the time-stamp counter and `prefetch(p)` asks for memory early, each one instruction.
   - Debugging: `--debug` builds stop at overflow, a bad index or a null dereference with the file and line, and write a `.pdb` beside the program or DLL (functions, statement lines, locals and parameters with their types) for Visual Studio, WinDbg and `dbghelp`.
   - Stacks: every thread gets 2 MiB, reserved and committed as it grows; `stack = "8MiB"` under `[package]`, `--stack 8MiB`, or `sync.spawn_with_stack` for more; `stack.run(size, f, ctx)` runs a call deeper than that on a stack of its own (a fiber on the same thread). A function whose frame cannot fit is a compile error, and a chain of calls that does not recurse but needs more stack than there is gets a warning naming it.
   - Thread-local variables: `threadlocal var COUNT: i64 = 0`, one copy per thread (Windows static TLS), in programs, DLLs, `--obj` objects and `strata link`.
   - Memory & safety: explicit manual allocation via `std.mem.Allocator`, an interface of `alloc(size, align) -> ?*u8`, in-place `resize` and sized `free` (`HeapAllocator` without zero fill and with any power-of-two alignment, `Arena` growing in blocks from any allocator, `FixedArena` over a caller's buffer for real-time code, `PageAllocator`, and `LocalAllocator` and `CoTaskAllocator` for memory Windows hands over), collections that take their allocator when made (`Vec.new[i64](&mem.heap)`) and copy their map and set keys, functions that take an `Allocator` for the results they build, `try_reserve` for code that copes with running out, a compile-time escape check that follows addresses through `let`s, records, interface values and calls and refuses a pointer, view or collection leaving the function that owns what it points into (a local, a local arena, a local collection's buffer), whether returned, stored in a global or stored where a caller can reach it, and rejection of a stack frame larger than the stack (2 MiB per thread unless `stack` in `strata.toml` or `--stack` says otherwise; nothing large is put on the stack that the program did not write there), a message naming the thread when a program runs out of stack anyway, and `--debug` runtime bounds + null-pointer dereference traps (plus full 32-bit Windows NTSTATUS crash diagnostics in `strata run`)
   - Library shape: one form and one vocabulary. An operation on a module's own type is a method without a prefix (`d.push_back(x)`, `m.get(k)` giving `?V`, `m.insert(k, v)` giving back the replaced `?V`, `Rng.new(seed)`), anything else is a free function without one (`str.trim(s)`, `fs.read_file(p)`), and nothing has a second name. `std` holds what every program needs; cryptography and codecs are in `kit/` (`kit.crypto.sha2`, `kit.crypto.hmac`, `kit.data.codec`), and SPEC.md's list of `std` modules is written by `strata doc std --into SPEC.md`. Iterators walk map keys, values and entries, sets, deques, ring buffers, `str.split` and `str.lines`, `utf8.code_points`, `fs.read_dir`, `BTree.iter` and `Graph.neighbors`; text sinks share `io.Writer`.
   - Generics & Reflection: monomorphized `[T]` with call-site type inference, multi-bound interface constraints `[T: A + B]`, and run-time descriptions of types built when compiling (`type_info(T)` and `std.reflect`'s `Any`, which one procedure walks to print or serialise any value), zero-macro comptime reflection (`type_name(T)`, `field_count`/`field_name`/`field_offset`/`field_size`)
   - Formatted output: `fmt.println("n = {}, hex {:x}, {:.2}", n, n, x)` takes any values, its format checked against them when compiling (`{:x}`, `{:b}`, `{:.2}`, widths and fill); each value is written through its type's description, so records, choices, arrays and optionals print too, and `fmt.write` and `fmt.format` write into any `Writer` or a new string.
   - Direct headerless Win64 FFI: `extern "foo.dll" fn ...` including variadics (`...`) and transparent Win64 by-value aggregate ABI; the calling convention is part of every function type (`extern fn` for C, `extern win64`, `extern com` for COM methods), Strata functions handed to foreign code get generated wrappers, data a DLL or object exports is imported in place (`extern "dll" var`, `extern "obj" var`), and C++ exceptions unwind through Strata frames ([hosting Lua 5.4](examples/lua_host/) built as C and as C++)

---

## Quick Start & CLI Commands

```powershell
cargo build --release       # the compiler, strata.exe, and rails, strata-rails.exe (see RAILS.md)

# Scaffold a project with strata.toml, then build and run it (from inside it, no name is needed)
strata new myapp
strata build myapp          # writes myapp\build\release\myapp.exe; a second build says "Up to date"
strata run myapp

# Compile, link, and execute natively on Windows x86_64
strata run examples/hello.str
strata run examples/hello.str --debug   # enables runtime bounds & null-deref checks
strata build examples/hello.str --debug  # also writes hello.pdb: functions, lines, locals and types for a debugger

# Build Console EXE, GUI EXE, Windows DLL, or AMD64 COFF .obj
strata build examples/hello.str -o hello.exe
strata build examples/hello.str --stack 8MiB   # a larger stack for the program's threads (default 2MiB)
strata build examples/mathlib.str --dll -o mathlib.dll
strata build examples/hello.str --obj -o hello.obj

# Archive COFF .obj files into a standard .lib and link into a native .exe
strata ar create libmath.lib a.obj b.obj
strata ar list libmath.lib
strata link main.obj libmath.lib -o app.exe

# Run native `test "..."` blocks: a failure or crash is one test's, and the rest run
strata test my_tests.str
strata test                                # every file of the project here, in parallel
strata test my_tests.str parse --both      # the tests named "...parse...", release then --debug
strata test --list --json                  # the tests, a line of JSON each
strata test --update                       # write what testing.expect_output is given as expected
strata test --no-cache                     # build and run everything, passes kept or not
echo 'test "t" { assert(1 + 1 == 2) }' | strata test -   # source from standard input

# The compiler's own checks: the Rust suites, and every Strata test block in both builds
cargo test --release
# ...and beside them: four fuzzers against Python, the examples against an earlier run, compile times
python tools/check/check.py fuzz target/release/strata.exe
python tools/check/check.py examples target/release/strata.exe --save runs/new --against runs/old
python tools/check/check.py ctime old/strata.exe target/release/strata.exe

# Make a library kit, install it into your per-user kit store, and list the store
strata new mykit --kit
strata kit install mykit
strata kit list

# Benchmark compile time, binary size, and native runtime
strata bench examples/bench_sieve.str --runs 5

# Inspect, format, document, and integrate with editors (LSP 3.17)
strata --version
strata check examples/hello.str --json
strata lint examples/hello.str
strata symbols examples/hello.str
strata disasm examples/hello.str
strata disasm examples/hello.str --debug   # each statement's source line beside its code
strata dump examples/hello.str
strata inspect hello.exe
strata ir examples/hello.str
strata doc std/vec.str -o vec_api.md
strata doc std --into SPEC.md              # rewrite SPEC.md's list of std modules
strata fmt examples/hello.str --write
strata fmt --check examples/hello.str
strata lsp
```

### Tests beside the code

A module's tests sit in its own file, after its code. What only the tests use is marked `test`, and only
the file's own test build reads it, so a program that imports the module never loads `std.testing`:

```strata
//! A stack of numbers.

use std.mem
test use std.testing

up type Stack = { items: *i64, len: i64, cap: i64, alloc: mem.Allocator }

up fn Stack.new(alloc: mem.Allocator, cap: i64) -> Stack {
    return Stack { items: mem.alloc_array[i64](alloc, cap), len: 0, cap: cap, alloc: alloc }
}

up fn Stack.push(self: *Stack, v: i64) {
    assert(self.len < self.cap)
    self.items[self.len] = v
    self.len += 1
}

up fn Stack.free(self: *Stack) {
    mem.free_array[i64](self.alloc, self.items, self.cap)
}

// =================================================================================
// Tests
// =================================================================================

test fn filled(n: i64) -> Stack {
    var s = Stack.new(&testing.alloc, n)
    loop i in 0..n { s.push(i * i) }
    return s
}

test "a stack keeps what is pushed" {
    var s = filled(4)
    defer s.free()
    assert(s.len == 4 && s.items[3] == 9)
}

test "a full stack refuses another" expects panic("assert(self.len < self.cap) failed") {
    var s = filled(2)
    s.push(5)
}
```

`strata test stack.str` runs them; `testing.alloc` fails a test that does not give back every block,
a failed `assert` shows the values it compared, and `--debug` adds the stack of every stop. See
REFERENCE.md §11 for `std.testing`, the runner and its caches.

### Native Windows GUI example

[Color Mixer](examples/color_mixer/src/main.str) uses Win32 sliders to adjust a live RGB swatch and copy its hex value. Its [project manifest](examples/color_mixer/strata.toml) sets `kind = "gui"`. After building the release compiler, run these commands from the repository root.

```powershell
Push-Location examples/color_mixer
..\..\target\release\strata.exe build
.\build\ColorMixer.exe
Pop-Location
```

---

## Live Benchmark (`examples/bench_sieve.str` — Sieve of Eratosthenes up to 1,000,000)

```text
Strata Benchmark: examples/bench_sieve.str
  Compile:  8.60 ms
  Binary:   4608 bytes (.text: 1054 bytes, 9 functions)
  Runtime:  median 6.51 ms | min 6.35 ms | max 6.65 ms (5 runs)
```

---

## Raw Windows bindings

Import [`std.windows`](std/windows.str) for Win64 DLL functions, SDK constants, handles, callbacks, and C-layout records. This module covers desktop windows and messages, GDI drawing, common controls, the clipboard, files, console I/O, UTF-16 conversion, timing, and events. The [Color Mixer](examples/color_mixer/src/main.str) uses the same public bindings.

```strata
use std.windows as win

up fn main() -> i64 {
    var utc = win.SYSTEMTIME {}
    win.GetSystemTime(&utc)
    return 0
}
```

The signatures follow the Win64 ABI. `BOOL` is a 32-bit integer. `W` text APIs take UTF-16 pointers, and callers supply the documented buffer lengths or terminators. Strata represents both mutable and const pointers as `?*T`, since C may hand over or accept null, so a result is checked before it is used; the object a COM method is called on stays `*T`. Raw handles follow each API's ownership and failure conventions. For example, compare a `CreateFileW` result cast to `i64` against `-1` and close a successful handle with `CloseHandle`. The 8-byte `OVERLAPPED.Anonymous` field holds the two file-offset words or a pointer value.

The generated source is included in the repo. To regenerate, use Python 3.11+ and Microsoft's [windows-sys 0.61.2](https://docs.rs/crate/windows-sys/0.61.2). The [generator](tools/gen_windows.py) lists the selected APIs by namespace.

```powershell
cargo info windows-sys@0.61.2
python tools/gen_windows.py
python tools/gen_windows.py --check
```

You can also supply an extracted crate with `--crate PATH`. Building or running Strata programs uses the checked-in declarations directly.

### Full Win64 namespace inventory

The batch generator scans every Win32 and WDK namespace in the pinned release and emits declarations for the Windows x64 user-mode target. Import individual namespaces using their upstream spelling. Shared records such as `RECT` work across namespaces and with the curated `std.windows` module.

```strata
use std.windows.Win32.Foundation as base
use std.windows.Win32.Graphics.Gdi as gdi

up fn main() -> i64 {
    var bounds = base.RECT {}
    if gdi.SetRect(&bounds, 0, 0, 640, 480) == 0 { return 1 }
    return 0
}
```

The batch includes `f32` APIs, mutually recursive types, by-value aggregate extern calls, and C variadic imports. The remaining exclusions are kernel-mode imports and declarations for other architectures. Each imported function requires the named module and export on the deployed Windows installation. See the [coverage table](std/windows/coverage.md) and [per-declaration exclusions](std/windows/unsupported.tsv).

Direct calls such as `gdi.PtInRect(&bounds, point)` accept the named record. For function-pointer callbacks, Win64 passes 1-, 2-, 4-, and 8-byte by-value records in integer slots. The generated callback type exposes the corresponding unsigned integer and its source comment identifies the Windows record. For variadic arguments, use the C default promotions explicitly, including `f32` to `f64` and 8- or 16-bit integers to `i32`.

C unions expose overlapping members. GUIDs and property keys are typed global values. ANSI and UTF-16 string constants are NUL-terminated arrays with static storage. Pass `&controls.WC_BUTTONW[0]`, for example, where Win32 expects a `PCWSTR`. Constants that share a name with a type carry the suffix `_VALUE`.

Flags and enums have types of their own. A flags type such as `HEAP_FLAGS` is a distinct integer whose constants carry it: they combine with `|`, and a `PAGE_PROTECTION_FLAGS` is refused where a `HEAP_FLAGS` is expected. An enum is a distinct integer too, since a later Windows may hand back a value the binding does not list. The exception is an enum only ever passed to Windows by value, whose values count on from 0 or 1: it is a choice with its integer type written, such as `COMPUTER_NAME_FORMAT`, so `ComputerNameNetBIOS.name()` and `COMPUTER_NAME_FORMAT.variants()` work. Convert with `as` where an API takes a plain integer, as `DuplicateHandle` takes an access mask. The flag types are those the `windows` crate of the same release (0.62.2) gives `|`; the generator reads it beside windows-sys.

```powershell
cargo info windows@0.62.2
python tools/gen_windows.py --batch
python tools/gen_windows.py --batch --check
```

## Vulkan bindings

[The Win64 Vulkan kit](kit/vk/README.md) includes generated Vulkan 1.0–1.4 bindings, typed command lookup and a system loader. Run `strata run examples/vulkan_probe.str` to create a device and retrieve a graphics queue. The [generator](tools/gen_vk.py) reads a pinned Khronos registry using Python's standard library. Applications use the included Strata source directly.

## Standard Library (`std/`) & Strata Kit (`kit/`)

Core `std/` focuses on OS/Win32 bindings, memory, concurrency, core containers, strings, I/O, networking, math, and primitives. Batteries-included domain, format, protocol, and algorithm libraries live in categorized folders under `kit/` (e.g., `use kit.data.json`, `use kit.net.http`, `use kit.crypto.aes`, `use kit.ds.btree`).

| Root / Category | Modules |
| :--- | :--- |
| **`std/` — OS, Win32 & Concurrency** | `win32`, `windows` (curated + full Win64 namespace inventory), `mem` (the `Allocator` contract: heap, pages, growing and fixed arenas, Windows' local and COM heaps), `simd` (`F64x2`/`I32x4` SSE2 + `F64x4`/`F32x8`/`I32x8` AVX2), `sync` (Win32 Threads + SRWLock + Atomics), `chan` (`Chan[T]`), `spsc` (lock-free `Spsc[T]`), `iocp`, `time`, `date`, `env`, `sys`, `proc`, `pipe`, `mmap`, `dynlib`, `reg`, `clip`, `term`, `stack` (`stack.run`: a deep call on a stack of its own), `io` (console output, the `Writer` text sink and number formatting), `fs` (files and `read_dir` walks), `path`, `net` (Winsock2 TCP/UDP) |
| **`std/` — Core Types, Containers & Primitives** | `iter` (`Iterator[T]`), `reflect` (`TypeInfo` descriptions from `type_info(T)`, `Any` values walked and written by one procedure, and comptime layout helpers), `vec` (`Vec[T]`), `deque`, `map`, `set`, `ring`, `heap`, `pool`, `bitset`, `bits` (`shl`, `shr`, `rotl`, `rotr`), `sort`, `algo`, `u128`, `math`, `rand`, `str` (`split` and `lines` iterators), `fmt` (`fmt.print("n = {}", n)`: formats checked when compiling, any value), `buf`, `utf8` (`code_points` iterator), `bin`, `bitstream`, `hash` (FNV-1a, CRC32, xxHash64, MurmurHash3, keyed SipHash), `cli`, `log` |
| **`kit/crypto/`** | `sha2` (SHA-256, SHA-512, in one call or in pieces with `Sha256` and `Sha512`), `sha3`, `blake2` (BLAKE2b), `hmac` (HMAC-SHA256, in pieces with `HmacSha256`; PBKDF2), `chacha` (ChaCha20, Poly1305, the AEAD), `ct` (constant-time compare), `aes` (AES-128/256 + CTR + GCM), `ed25519`, `x25519`, `hkdf`, `jwt`, `totp`. A cipher refuses a message its block counter cannot cover with `TooLong` rather than reuse keystream; none of them copies a message to hash or authenticate it |
| **`kit/data/`** | `codec` (Base64, Base64URL, Base32, Base58, hex), `json`, `toml`, `xml`, `csv`, `ini`, `cbor`, `msgpack`, `protobuf` (wire format), `asn1`, `pem`. Each parser reads without copying where it can and puts the rest in the allocator it is given; what a document may lack is `?T` (`json.as_str`, `ini.get`, `CsvTable.cell`, `CborVal.map_get`, an integer's `ival` when it does not fit an `i64`) |
| **`kit/net/`** | `http`, `https`, `ws`, `url`, `dns` |
| **`kit/ds/`** | `btree`, `lru`, `ecs`, `bvh`, `quadtree`, `dsu`, `fenwick`, `segtree`, `trie`, `bloom`, `graph`, `dijkstra`, `astar`, `flow` (Dinic max flow and minimum cut), `interval_tree` (intervals overlapping a point or range in logarithmic time), `kdtree`, `mpmc` (a bounded lock-free queue), `roaring` (compressed bitmaps of `u32` values: array, bitmap and run chunks, union and intersection), `slotmap` (values behind generational handles: a handle to a removed value is refused, never reaching the slot's next one; insert, remove and lookup in constant time, the values kept together for walking), `workdeque` (a Chase–Lev work-stealing deque of 64-bit items: the owner pushes and pops at the bottom, any thread steals from the top, growing as it fills; checked under rails' `threads`). Each structure takes its allocator when it is made (`dsu.Dsu.new(alloc, n)`, `mpmc.Mpmc.new(alloc, capacity)`) and keeps its searches' working memory on it; what may be missing is `?T`, as with `LruCache.get`, `KdTree.nearest`, `Fenwick.lower_bound` and `SegTree.query_min` |
| **`kit/compress/`** | `lz`, `lz4`, `huffman`, `deflate` (RFC 1951, stored, fixed and dynamic blocks, levels 0 to 9), `zlib` and `gzip` (compress and decompress on `deflate`), `crc`, `tar` |
| **`kit/media/`** | `png`, `bmp`, `wav` |
| **`kit/audio/`** | A port of miniaudio 0.11.26 for Windows (WASAPI): `engine` (sounds, groups, 3D, fades), `resource`, `graph`, `device`, decoders (`wav`, `flac`, `mp3`) and a WAV `encoder`, `dataconv`, `filter`, `effects`, `spatial`, `gen`. Every owner takes the allocator it uses when it is made (`engine_init(alloc, cfg)`, `cfg.manager_init(alloc)`, `device.context_init(alloc, ...)`) and what it makes shares it; channels and flags are distinct types (`core.Channel`, `SourceFlags`), and a range or loop end, a pinned listener or a bus count that may be absent is `?i64`. See `kit/audio/PORT.md`. |
| **`kit/window/`** | Windows desktop app lifecycle, windows, keyboard and mouse events, and a timed event loop. |
| **`kit/pixelbuffer/`** | `buffer` for CPU pixels and `presenter` for Windows software presentation. |
| **`kit/ui/`** | `controls` for layout and interaction, `workbench` for themed software-drawn controls. |
| **`kit/text/`** | `font`, `fontbook`, `glyph`, `atlas`, `runs`, `paragraph`, `typography`, `edit`, `rope` (a balanced tree of pieces for editing large text: inserts, deletes, copies and line lookups in logarithmic time), `lex` (a scanner that copies nothing; past the end `peek` and `next` are `null`, and a number an `i64` cannot hold is `OutOfRange`), `regex`, `glob`, `markdown`, `table`, `diff`, `semver`, `uuid`, `case` (identifiers between `snake_case`, `SCREAMING_SNAKE_CASE`, `kebab-case`, `camelCase`, `PascalCase` and `Title Case`, so a variant's name becomes an option and converts back), `fuzzy` (Levenshtein and Damerau-Levenshtein distance, a bounded distance that stops once past its bound, and the nearest of many names: the "did you mean" of an option or a test filter) |
| **`kit/math/`** | `bigint`, `complex` (FFT), `linalg`, `geom`, `stats`, `growth` (constant, linear, `n log n` or quadratic, from measured cost) |
| **`kit/testing/`** | `prop` (property-based testing: a property tried on values a `Source` makes from a seed, numbers, text and lists, and a value it fails on shrunk to a smallest one through the choices it was made from, as Hypothesis does) |
| **`kit/vk/`** | `api`, `dispatch`, `loader` (Vulkan, Win64) |

For a desktop app, import `kit.window.run`, make an `App` with `run.App.new(alloc)` (it, its event queue and its windows' state come from that allocator; `free` it at the end), and implement `ready`, `event`, and `frame` on your handler. Use `ControlFlow.Wait` for an event-driven UI, `WaitMs(n)` for periodic updates, or `Poll` for continuous frames. The first frame has a zero delta. Each window has a stable ID, and each member of the event queue carries its window ID. On the second press of a Windows double-click, the usual `MouseDown` event has `double_click` set to true. A handler can set `cx.close_on_request = false` to decide when to close a window. For a custom loop, `kit.window.app` exposes `poll` and `wait` directly. Create, drive, and destroy an app on the same thread.

For worker-driven updates, create a `WakeProxy` with `a.waker()` on the app thread and give one proxy to each worker. Publish the work to your synchronized queue, then call `proxy.wake()`. The app receives `EventKind.Wake` with window ID 0, including in `ControlFlow.Wait`. Several signals can produce one event, so drain your work queue when it arrives. Each worker calls `proxy.free()` when finished. A proxy can safely outlive its app.

For mouse-look, `a.set_raw_mouse(id, true)` enables `RawMouseMotion(dx, dy)` in relative device counts while the window receives foreground input. Ordinary pointer events continue to carry client coordinates. The method returns false if another consumer already registered the native mouse.

For text editors, `a.set_ime_enabled(id, true)` enables inline composition. Display `ImePreedit(text, cursor)` as temporary text and insert `ImeCommit(text)` once. Clear temporary text on `ImeEnded` and continue accepting ordinary `Char` events. The cursor is a UTF-8 byte offset or -1 when unavailable. Copy event text you need beyond the next successful poll or wait, or beyond app destruction. Use `a.set_ime_caret(id, x, y, width, height)` to place the candidate list at the caret in physical client pixels.

Give each window a runtime icon with `WindowConfig.icon`. Use `run.WindowIcon.Rgba(width, height, bytes)` for tightly packed, top-down RGBA8 with straight alpha, or `run.WindowIcon.IcoFile(path)` for a Windows ICO file. Relative paths resolve from the process working directory. The kit creates the small and large native icons before the window appears, so the input bytes can be released when creation returns. To replace the pair, call `a.set_icon(id, icon)`. A failed replacement preserves the previous icon. Pass `run.WindowIcon.SystemDefault` to reset it. Windows draws the small icon in a native title bar. Apps with custom chrome draw any in-content icon themselves. The executable's Explorer icon is a separate build resource.

Build the runnable [window app example](examples/window_app/src/main.str) with `strata build` from `examples/window_app`. Press Space to change its title or Esc to close it.

For an app-drawn frame, set `WindowConfig { custom_chrome: true }`. The app draws the entire client surface. Call `a.set_titlebar_drag_area(id, height, left, right)` to make the top band draggable and reserve space at either end for buttons or other controls. Measurements are physical client pixels. Update them when the scale factor changes. Windows handles moving the window and resizing its edges. Use `minimize`, `maximize`, `restore`, and `request_close` for custom buttons. A close request reaches the app's usual confirmation handler. Cancel an in-progress button press on `MouseCaptureLost`.

Set `WindowConfig.corner_style` to `run.CornerStyle.SystemDefault` (the default), `Square`, or `Rounded`. This controls the outer shape of both custom and native frames on Windows 10. To change a live window, call `a.set_corner_style(id, run.CornerStyle.Rounded)`. Explicit styles use a Win32 window region. Rounded corners use an 8-DIP radius. Maximizing or entering fullscreen uses the full available rectangle, and restoring the window reapplies its selected shape.

For CPU rendering, import `kit.pixelbuffer.buffer` to use a `PixelBuffer` on its own. Images are top-down, with one opaque `0x00RRGGBB` word per pixel. `pixels.row(y)` returns a writable slice and `pixels.stride` counts words per row. Resizing to new dimensions clears the image. An allocation failure leaves the old image usable.

To display the image, import `kit.pixelbuffer.presenter`, which also exposes the buffer types. The following function attaches an image to an existing window.

```strata
use kit.pixelbuffer.presenter
use kit.window.run

// Store image in app-owned state that lives as long as the paint handler.
fn attach_image(a: *run.App, id: run.WindowId, image: *presenter.PixelBuffer) -> bool {
    if !image.resize(320, 180) { return false }
    image.pixels.clear(0x182534)
    image.pixels.fill_rect(24, 24, 72, 72, 0xFF7744)
    return presenter.attach(a, id, image)
}
```

The Windows presenter scales the image to fill the client area on exposure and during live resize. After editing pixels on the UI thread, call `a.request_redraw(id)`. Close the window or call `a.clear_paint_handler(id)` before moving or destroying an attached buffer.

For a UI that lays itself out at the current client size, register `a.set_paint_handler(id, draw, data)`. This low-level window hook supplies a borrowed native window DC. The software kit's `GdiSurface` provides a reusable offscreen bitmap with both a CPU pixel view and a GDI drawing DC for text. Resize it to the dimensions in `run.PaintCanvas`, draw the full scene, then call `surface.present(canvas)`. Keep callbacks limited to drawing, and keep their data alive until the handler is cleared or the window closes.

Run `strata build` in `examples/custom_titlebar` to build the [custom title-bar example](examples/custom_titlebar/src/main.str). It draws its own buttons and displays the live client size.

### Fonts and single-line text

Import `kit.text.font` to resolve a Windows system font and shape a UTF-8 line. `font.Spec` selects a family, logical em size, weight, and italic style. `Face.load` takes a GDI device context and the window's DPI scale. The resulting face exposes ascent, descent, height, and external leading in physical pixels. The workbench uses this module for labels and text measurement.

Every owner in the text and UI kits takes its allocator when it is made and keeps it: `font.Face.new(alloc)`, `font.Line.new(alloc)`, `paragraph.Layout.new(alloc)`, `runs.Paragraph.new(alloc)`, `atlas.Atlas.new(alloc)`, `fontbook.Cache.new(alloc)`, `edit.Editor.new(alloc, multiline)`, `textarea.TextArea.new(alloc)`, `ui.Painter.new(alloc)` and the rest, each released with `free()`. The examples here use `&mem.heap`.

```strata
// dc is a live GDI drawing context, for example a kit.pixelbuffer GdiSurface's dc.
var face = font.Face.new(&mem.heap)
defer face.free()
if !face.load(dc, font.Spec { family: "Segoe UI", size: 16.0 }, scale) { return false }
var line = font.Line.new(&mem.heap)
defer line.free()
if !line.shape(dc, &face, "café", font.Direction.LeftToRight) { return false }
let byte = line.hit_test(mouse_x - origin_x)
if byte == null { return false }
let caret = line.caret_x(byte)
return line.draw(origin_x, origin_y, 0xECECEC, clip)
```

The origin is the top left of the line. The clip rectangle is in physical client pixels. `Line` owns its text and shaping data and borrows the face and drawing context. Reuse it for drawing and hit testing while those resources are live. `GdiSurface.resize` preserves the memory drawing context when it replaces the backing bitmap. Reshape the line when the context, font, text, or paragraph direction changes. Invalid UTF-8 and embedded line breaks cause shaping to fail and preserve the previous layout. Caret offsets are UTF-8 byte offsets at native cursor stops. At a bidirectional boundary, `caret_x` returns the leading edge of the following character, or the trailing edge of the final character at end of line. `caret_x` is null for an offset that is not a caret stop, and `hit_test` for a line that has not been shaped.

To ship a font with an app, supply its internal family name and a UTF-8 path. For example, from the repository root this loads the TrueType test fixture.

```strata
var face = font.Face.new(&mem.heap)
defer face.free()
let spec = font.Spec { family: "Strata Fixture TT", size: 18.0 }
if !face.load_file(dc, "tests/fixtures/strata-fixture.ttf", spec, scale) { return false }
```

For bytes from an asset pack, call `face.load_bytes(dc, bytes, spec, scale)` with a `[]u8`. Both loaders verify the selected family and font data before replacing the face. A failed load leaves the previous face usable. For a TTC, use the internal family name of the member you want. The registration is private to the process and owned by the face. You can release the input bytes after loading and destroy the face after its shaped lines and layouts. `face.family_name()` returns the actual selected family as a borrowed UTF-8 string for bundled and system fonts.

Run `strata test tests/font.str` from the repository root for bundled TrueType, OpenType and collection fixtures, font metrics, Unicode caret placement, bidirectional layout, and clipped glyph rendering.

### Grapheme boundaries and input

Cursor movement, deletion, wrapping and trimming respect Unicode 17 extended
grapheme boundaries, keeping combining marks, flags and joined emoji together.
Native shaping can further restrict caret positions. Single-line paste stops
at the first hard line break, including NEL, U+2028 and U+2029.

Run `strata test tests/grapheme.str` for the Unicode conformance cases.
`python tools/gen_graphemes.py` regenerates the tables and tests from
checksum-pinned Unicode data. See `tools/unicode-LICENSE.txt`.

### Font discovery, reuse and fallback

Import `kit.text.fontbook` for installed fonts. Call `catalog.load(dc)` on a `fontbook.Catalog.new(&mem.heap)` to list families, or `catalog.load_styles(dc, family)` to list one family's styles. Iterate `catalog.entries[0..catalog.count]` and read each entry's `name()`, `weight` and `italic`. The catalog merges repeated character sets and skips vertical @ aliases. Use `find(name)` for a case-insensitive lookup or `closest(weight, italic)` on a style list to match slant first and weight second. Names and entry pointers live until the next successful load or `free()`.

Keep one `fontbook.Cache` per drawing context. It reuses system faces by family, scaled em size, weight and italic style. A substituted family returns `null`. The configurable `limit` defaults to 128 faces. Once full, the cache still serves hits and refuses new entries so existing pointers stay valid. Leave cached faces unchanged and destroy the cache after every dependent layout.

```strata
var cache = fontbook.Cache.new(&mem.heap)
defer cache.free()
let base = cache.get(dc, font.Spec { family: "Consolas" }, scale)
let emoji = cache.get(dc, font.Spec { family: "Segoe UI Emoji" }, scale)
if base == null || emoji == null { return false }
let chain: [1]*font.Face = [emoji]
var plan = fontbook.Fallback.new(&mem.heap)
defer plan.free()
if !plan.resolve(dc, base, text, chain[0..1]) { return false }
var layout = paragraph.Layout.new(&mem.heap)
defer layout.free()
if !layout.shape_faces(dc, base, text, width, 2, font.Direction.LeftToRight, plan.spans()) { return false }
return layout.draw(x, y, rgb, clip, 0, 0)
```

The requested face gets first choice for each cluster, followed by the chain in order. You can include faces loaded from files or bytes. If no face covers the cluster, the face with the fewest uncovered scalars wins, with ties going to the earliest face. Inspect `plan.missing[0..plan.missing_count]` for each remaining `codepoint` and its half-open UTF-8 byte range `[start, end)`. A failed resolution leaves the previous plan intact.

For a scrolling editor, let the text area resolve fonts as each logical line enters the layout. Supply host styles in document byte coordinates. An empty style slice uses the base face throughout.

```strata
let none: ?*font.FaceSpan = null
if !area.prepare_fallback(dc, base, clip, 2, font.Direction.LeftToRight, mem.view(none, 0), chain[0..1]) { return false }
return area.draw(0xEEEEEE)
```

The layout copies the ordered face pointers. Keep the faces alive and unchanged until invalidation. Edits, IME previews, undo, scrolling and rewrapping retain the chain. Call `prepare_fallback` again with updated styles when they change. Calling `prepare` or `prepare_faces` clears the chain. Standalone layouts can use `layout.shape_fallback(dc, base, source, width, gap, direction, styles, chain, target, height, index)`. A positive height selects a window around the target byte. Each resident logical line is resolved as a unit, so one very long line can still be expensive.

For a complete missing-glyph report or a fully formatted block, use `plan.resolve_source(dc, base, area.editor.display().source(), styles, chain)` and pass `plan.spans()` to `area.prepare_formatted`. This reads the whole source. For just a range of complete lines, `plan.resolve_segment(dc, base, text, offset, styles, chain)` accepts a slice starting at document byte `offset`. Both styles and results use document offsets. Reuse the plan across repaints until displayed text, styles or fonts change.

`face.glyph_index(dc, cp)` returns a nominal glyph ID, zero for a missing scalar, or null on invalid input or query failure. `face.has_glyph(dc, cp)` tests for a positive ID. Coverage uses the face's cached OpenType character map (formats 4, 12 and 13), with a BMP-only GDI lookup for legacy fonts. Coverage cannot guarantee a particular emoji sequence or ligature. Windows may still draw a system substitute for a reported gap.

### Grayscale glyphs and CPU drawing

Use `kit.text.glyph` for individual masks and positioned glyphs. A loaded face needs a Windows drawing context to rasterize glyphs. Once cached, a mask can draw into any valid `kit.pixelbuffer.buffer.Pixels` view. This example places a single capital A at x = 12 on baseline 44.

```strata
let mask = face.rasterize_scalar(dc, 65)
if mask == null { return false }
return mask.draw(image.pixels, 12, 44, 0xE0E8FF, 255, clip)
```

- `face.rasterize_scalar(dc, cp)` looks up one nominal Unicode character and returns `null` when absent. Use `face.rasterize(dc, index)` for a glyph ID from that face, including index zero for its missing-glyph shape.
- `mask.data` holds top-down 8-bit coverage from 0 to 255. Read `width` bytes per row and advance by `stride` bytes. Position the top left at `(x + left, baseline - top)`. An empty mask can still have an advance. Check the dimensions before reading the data.
- `mask.draw` blends RGB using coverage and opacity, clipped to the destination and the supplied rectangle. Right and bottom edges are exclusive. For a batch, pass a slice of `glyph.Placement { index, x, baseline }` to `face.draw_glyphs(dc, image.pixels, items, rgb, opacity, clip)`. A failure leaves any earlier glyphs painted.
- The caller supplies absolute positions. Use shaped advances for contextual text. The nominal `advance_x` and `advance_y` omit kerning and shaping. Existing line and paragraph drawing still use native text rendering. The mask path supports grayscale outlines and has no color glyph layers.

Each face lazily caches masks by drawing context and glyph ID. Use a stable pixel mapping on that context. Call `face.glyphs.clear()` when changing the mapping or retiring the context. The default budget is 1 MiB per face for masks and entries, plus a small bucket table. `face.glyphs.set_budget(bytes)` trims the least recently used entries. An oversized glyph returns `null` without evicting existing entries. Reloading the face keeps the budget and clears cached data on success.

Masks are borrowed. Finish drawing or copy their bytes before another lookup can evict them. Reducing the budget, clearing the cache, reloading or destroying the face can also invalidate pointers. Inspect `face.glyphs.count`, `bytes`, `hits` and `misses` to measure reuse.

Run `strata run examples/glyph_bench.str` to compare cold and warm draws of 94 positioned glyphs. The timings include rasterization on misses and CPU blending. They exclude character lookup, layout, clearing the destination and presentation.

### Glyph atlas and texture uploads

`kit.text.atlas` packs grayscale glyphs into CPU-owned A8 pages. It emits ordered, clipped commands for solid rectangles and textured glyphs. The backend handles device creation, texture transfers and draw submission. Run `strata run examples/glyph_atlas.str` to see simulated uploads for initial text, an unchanged frame, a selection change and a one-character edit.

Keep an `atlas.Atlas.new(&mem.heap)` and an `atlas.Batch.new(&mem.heap)` alive between frames. Call `pages.init(512, 512, 4)` once for up to four lazily allocated 512 × 512 pages (1 MiB of texels total, plus metadata). Free the batch and atlas when finished. For a prepared `runs.Paragraph` named `ink`, the frame loop looks like this.

```strata
if !pages.begin_frame() { return false }
defer pages.end_frame()
let clip = atlas.Rect { right: 800, bottom: 600 }
if !batch.build(&pages, &ink, 8, 12, clip) { return false }
loop i in 0..pages.count as i64 {
    var u = atlas.Upload {}
    if pages.pending(i as i32, &u) {
        // Copy the dirty rectangle to the backend before acknowledging it.
        if !upload_texture(&u) || !pages.ack(u) { return false }
    }
}
return submit_quads(batch.quads[0..batch.count])
```

`upload_texture` and `submit_quads` are application hooks. The plain `build` and `build_line` methods emit white foreground masks. For syntax colors, backgrounds, selections and decorations, use `batch.build_spans(&pages, &ink, x, y, clip, paint, spans)` or `batch.build_line_spans` with a `runs.GlyphLine`. The `runs.Paint` and `font.PaintSpan` arguments have the same meaning as in software drawing. Append a custom caret with `batch.add_caret(&pages, paint, caret, clip)`, where both rectangles are `atlas.Rect` values. Each `atlas.Quad` names the page whose texels it samples; its `page` is null for a solid rectangle, which samples none. A glyph with no pixels, such as a space, gets a `Region` whose `page` is null too.

For a prepared text area, replace the build call inside the frame with the following. The editor supplies selection, composition, caret, scroll position and clipping. Retain the snapshot and batch across frames.

```strata
let paint = runs.Paint { rgb: 0xE6E6E6, selection_bg: 0x264F78, ime_rgb: 0x75C6FF }
if !area.build_batch(&ink, &pages, &batch, paint, spans) { return false }
```

On an unchanged frame, `batch.retain(&pages)` validates and pins the previous batch. Rebuild on failure or whenever content, placement, clipping, selection, caret visibility or paint changes. Recoloring existing glyphs can reuse the same page data.

- Read `batch.quads[0..batch.count]` in order. Each command has exclusive right and bottom edges, straight `0xRRGGBB` color in `rgb` and an `opacity` byte. Preserve order across page changes. Sorting by texture can put backgrounds over glyphs.
- For `page == -1`, fill the rectangle with the command color and opacity. No texture is needed. For `page >= 0`, sample that page at the normalized top-down UV edges, multiply coverage by opacity and blend the color over the destination. A one-texel transparent border separates glyphs for bilinear sampling. The software path rounds effective alpha to `(coverage * opacity + 127) / 255` with integer division.
- `pending` returns a borrowed pointer to the first dirty byte. Copy `right - left` bytes per row using `stride` as the source pitch. A new or recycled page needs one full upload. Later writes accumulate one bounding rectangle per page. A stale acknowledgement cannot clear newer writes. Call `invalidate_uploads()` after losing device textures.
- Accessed pages stay pinned until `end_frame()`. Reclamation recycles the least recently used unpinned page. A glyph too large for a page, or a full set of pinned pages, makes a build fail and empties its output. Increase capacity or submit smaller batches with appropriate synchronization. A backend must finish reading borrowed CPU data and protect in-flight texture reads before reusing storage.
- `pages.get(dc, face, index, &region)` looks up a face-specific glyph. A space can return an advance with `page == -1` and no texels. `pages.put(key, index, &mask, &region)` accepts caller-supplied masks in a separate key space. Use a fresh key when the source changes. `pages.valid(region)` checks residency, and `pages.mask(region, &view)` borrows the stored pixels until recycling. Keep the DC mapping stable and reinitialize the atlas if replacing the drawing context or changing its mapping.

### Shaped glyph runs and software paragraphs

Import `kit.text.runs` to inspect the positioned glyphs of a shaped line or paint a paragraph into a CPU pixel buffer. Extract once after layout changes and reuse the snapshot across repaints. For example, given a prepared `paragraph.Layout` named `layout` and an allocated pixel buffer named `image`,

```strata
var ink = runs.Paragraph.new(&mem.heap)
defer ink.free()
if !ink.extract(&layout) { return false }
return ink.draw(image.pixels, x, y, 0xE0E8FF, 255, clip)
```

For a single `font.Line`, use `var ink = runs.GlyphLine.new(&mem.heap)` and `ink.extract(&line, origin)`. Set `origin` to the document byte at which the line begins. Both snapshot types retain their source analyses, so the original layout can be freed after extraction. Keep the drawing context and every externally supplied face alive and unchanged until the snapshot is freed. Failed extraction preserves the previous snapshot.

- `ink.rows[i]` in a paragraph carries the row's `x`, `y`, document range and `line`. Only resident rows are extracted. An ellipsis is a separate synthetic marker with its own offsets.
- `line.runs[0..line.count]` follows visual order. Each run exposes its resolved `face`, bidi `level`, baseline, width and document range. Tabs advance the pen without emitting glyphs.
- `run.glyphs[0..run.count]` exposes face-specific IDs, advances and placement offsets. Each glyph's `x` and `baseline` already include its offsets and are relative to the line's top left. Positive y points down. The half-open UTF-8 cluster range `[start, end)` may cover multiple characters or be shared by several glyphs. RTL runs can have decreasing byte positions.
- Extraction uses Uniscribe to shape script and face segments again, then fits each cluster to the measured layout advances. Supply explicit fallback through `shape_fallback`, `prepare_fallback` or face spans. Automatic Windows font linking is opaque. The snapshot counts glyph ID zero in `missing` and draws that face's missing-glyph shape. A single shaping segment is limited to 65,535 UTF-16 units and 65,535 glyphs.
- Software drawing uses grayscale masks and respects paragraph clips, alignment, baseline shifts, spacing and ellipses. Use `draw` for a single foreground color or `draw_spans` for styled text.

### Software text painting

Both `runs.GlyphLine` and `runs.Paragraph` accept the same sorted, nonoverlapping `font.PaintSpan` ranges as native drawing. Positions use half-open UTF-8 byte ranges in the displayed document. A cluster takes the color and decorations at its first byte. For example, this highlights the first three ASCII characters of an extracted paragraph.

```strata
let spans: [1]font.PaintSpan = [
    font.PaintSpan { start: 0, end: 3, rgb: 0xCEACFF, background: 0x302640, underline: true }]
let paint = runs.Paint { rgb: 0xE6E6E6, selection_bg: 0x264F78, selection_rgb: 0xFFFFFF }
return ink.draw_spans(image.pixels, x, y, clip, paint, spans[0..1])
```

Set `paint.anchor` and `paint.caret` to select text in either direction. Selection replaces the span foreground and background and suppresses its underline and strike. Selected hard breaks get a short highlight at the row edge. The `ime_start` and `ime_end` range draws an underline in `ime_rgb`. An IME underline takes priority over a regular underline. Opacity applies separately to each paint operation. A span background of `0xFFFFFFFF` leaves the destination unchanged.

For an editor, prepare the text area as usual. Retain a `runs.Paragraph.new(&mem.heap)` called `ink` and call `area.draw_pixels(&ink, image.pixels, paint, spans)` each frame. The editor supplies its selection, composition range and focused caret. Supply spans for `area.editor.display()`, including preview text. Clear or repaint the destination behind the editor before drawing. The software path leaves the existing native `area.draw_spans` available.

`ink.update(&layout)` retains glyph rows whose native analyses are still shared with the layout. The editor calls it automatically. Paint-only updates keep the existing row array. On an edit, resize or scroll, unchanged rows can move to new positions and their UTF-8 offsets follow the document. A failed update leaves the previous snapshot usable. Destroy the snapshot before releasing its borrowed faces or drawing context.

After a successful update, `ink.reused` counts retained rows and `ink.count - ink.reused` counts newly extracted rows. Calling `ink.extract(&layout)` forces a fresh snapshot and resets `reused` to zero. A layout rebuilt from scratch can have identical text but different analyses. Reacquire any borrowed row or glyph pointers after updating the snapshot.

Run `strata run examples/glyph_update_bench.str` to compare incremental updates with fresh extraction on the same layout. The benchmark uses 10,000 buffered lines in an 800 × 480 viewport. It reports medians over 31 single-character edits and 31 one-line scrolls. Timings in microseconds cover snapshot creation and replacement. They exclude editing, layout, rasterization, painting and presentation.

### Typography and paragraph boxes

Import `kit.text.typography as ty` alongside `kit.text.paragraph` and `kit.text.font`. Use `layout.format` for a single face, `layout.format_faces` for styled text, or `layout.format_source` for a borrowed editor source. Sizes and offsets are physical pixels.

```strata
var layout = paragraph.Layout.new(&mem.heap)
defer layout.free()
let style = ty.Format {
    width: 320, height: 96, align: ty.Align.Center, vertical: ty.Vertical.Middle,
    line_height: 24, max_lines: 3, overflow: ty.Overflow.Ellipsis,
}
let faces: [1]font.FaceSpan = [
    font.FaceSpan { start: 1, end: 2, face: &face, baseline: font.Baseline.Subscript }]
let paint: [1]font.PaintSpan = [
    font.PaintSpan { start: 0, end: 3, rgb: 0x15345C, background: 0xDCEBFF }]
if !layout.format_faces(dc, &face, "H2O at room temperature", style, faces[0..1]) { return false }
return layout.draw_spans(x, y, 0x303030, clip, 0, 0, paint[0..1])
```

- `Align.Start` follows the paragraph direction. `Left`, `Center`, `Right` and `Justify` are also available. Justification expands spaces on soft-wrapped rows. Each hard paragraph uses its first strong direction, falling back to `direction` for neutral text. Set `auto_direction: false` to force `direction`.
- `Vertical.Top`, `Middle` and `Bottom` position the text within `height`. Zero width or height leaves that axis unconstrained. `line_height` sets a minimum line box, `gap` separates rows, and `before` and `after` add space around each hard paragraph.
- `indent` measures from the leading edge. `first_indent` adds a signed offset on the first row. For a hanging indent, use `indent: 20, first_indent: -20`.
- `letter_spacing` adjusts the distance between cursor clusters. `word_spacing` adjusts spaces. Set `tab_stops` to a strictly increasing slice of positive positions from the row origin and `tab_interval` to a repeating interval beyond the last stop. Layout copies the stops and face ranges.
- Set `wrap: false` for single-line labels. `max_lines` limits visual rows, with zero allowing all rows. `Overflow.Clip` clips to the box. `Ellipsis` shortens text at a cursor boundary and adds a marker. `Visible` allows drawing beyond the box. The caller's clip always applies. Check `layout.truncated` for omitted content and `layout.contains(byte)` before querying its geometry.
- `font.Baseline.Superscript` and `Subscript` scale the requested face to 70% and move its baseline. `PaintSpan` supports `strike`, `underline` and an optional RGB `background`. Selection colors take precedence.

For editable blocks call `area.prepare_formatted(dc, &face, clip, style, faces)`. The viewport supplies width and height. Editing requires wrapping, unlimited lines and either clip or visible overflow. Formatted blocks reflow in full after changes. For large documents use `area.prepare` or `area.prepare_faces` to retain viewport virtualization.

### Multiline text layout

`kit.text.paragraph.Layout` lays out UTF-8 text using a `kit.text.font.Face`. Pass a wrap width and row gap in physical pixels to `layout.shape(dc, &face, text, width, gap, direction)`. A width of zero keeps hard line breaks only. Word wrapping follows native soft-break opportunities and falls back to a cursor cluster for a long unbroken word. A cluster wider than the column gets its own row. CRLF counts as one hard break. LF, CR, NEL, and the Unicode line and paragraph separators also start new rows.

`paragraph.rows_of(&layout)[0..layout.count]` holds the shaped visual rows, their source byte ranges, logical line numbers (zero-based), and vertical positions. Call `layout.draw(x, y, rgb, clip, anchor, caret)` to draw a clipped selection. For a pointer position relative to the text origin, `layout.hit_test(x, y)` returns a caret, null only for a layout with no rows. Keep the whole caret: at a soft wrap, its `upstream` field distinguishes the end of the preceding row from the start of the next. `layout.point(caret)` gives where a caret is drawn, null when the caret is outside the laid-out rows or inside a character; `layout.word_hit(x, y)` gives the word under a point as a `font.ByteRange`, null when there is none. For repeated Up/Down presses, take the point's `x` once and pass that preferred column to `layout.vertical` on each move. `layout.page(caret, down, viewport_height, preferred_x)` moves by a page of visual rows. The viewport height is in physical pixels. `step`, `vertical` and `page` return null when the caret they start from has no point.

Use `font.FaceSpan` to change the family, size or weight within a paragraph. Each range uses sorted, nonoverlapping UTF-8 byte offsets with an exclusive end. A cursor cluster takes the face at its first byte. The faces on each row share a baseline. Wrapping, selection and pointer hits use their measured advances.

```strata
// Draw "CD" in a larger bold face. The caller supplies the loaded base face and DC.
var emphasis = font.Face.new(&mem.heap)
defer emphasis.free()
if !emphasis.load(dc, font.Spec { family: "Segoe UI", size: 24.0, weight: 700 }, scale) { return false }
let faces: [1]font.FaceSpan = [font.FaceSpan { start: 3, end: 5, face: &emphasis }]
var layout = paragraph.Layout.new(&mem.heap)
defer layout.free()
if !layout.shape_faces(dc, &base, "ab CD ef", width, 2, font.Direction.LeftToRight, faces[0..1]) { return false }
return layout.draw(x, y, rgb, clip, 0, 0)
```

The layout copies the ranges. Keep every face loaded at a stable address until the layout is destroyed or the text area is invalidated. For editable text, call `area.prepare_faces(dc, &base, clip, gap, direction, faces)` with ranges for the displayed UTF-8 bytes from `area.editor.display().source()`, including after undo and during IME preview. The host supplies the styling. Undo restores text and selection. Call `area.prepare` to return to the base face throughout.

For syntax colors and underlines, pass sorted, nonoverlapping `font.PaintSpan` ranges to `layout.draw_spans(x, y, rgb, clip, anchor, caret, spans)` or `area.draw_spans(rgb, spans)`. Each range uses half-open UTF-8 byte offsets in the displayed text. A cursor cluster takes the style of its first byte. Ranges can cross soft and hard line breaks. Selection and IME highlighting take precedence, and changing the spans reuses the existing layout.

```strata
// Color "fn" in the displayed text "fn add" and underline "add".
let spans: [2]font.PaintSpan = [
    font.PaintSpan { start: 0, end: 2, rgb: 0xE6AF87 },
    font.PaintSpan { start: 3, end: 6, rgb: 0x9BD8BC, underline: true }]
return area.draw_spans(0xEEEEEE, spans[0..2])
```

The layout owns the shaped rows and borrows the drawing context and face. Destroy it before replacing either. Reflow on changes to width, font, DPI, text, or base direction. The workbench source preview supports drag selection, Shift+arrows, Ctrl+A/C, and wheel scrolling when focused. Run `strata test tests/paragraph.str` to exercise wrapping, selection and caret placement.

### Editable multiline text

`kit.ui.textarea.TextArea` combines paragraph layout with a multiline `kit.text.edit.Editor`. Initialize the document with `area.editor.load(text)`, which clears history only on success. Use `area.editor.replace_range(start, end, utf8)` for one undoable change with half-open UTF-8 byte offsets. Range endpoints cannot split a UTF-8 scalar or a CRLF. The buffer preserves pasted line endings; pressing Enter inserts LF. Backspace and Delete join adjacent logical lines in one edit. Resizing changes only the layout.

For large multiline documents, `area.editor.load_buffered(text)` stores blocks of roughly 4 KiB ending at complete hard breaks. An edit rebuilds the affected blocks and adjusts offsets and line numbers in later block records. Unchanged blocks can be shared during IME preview. A very long line stays in one block. The workbench preview uses this mode.

Use `value.length()`, `value.read(first, last)`, `value.selection()` and `value.contents()` with either storage mode. The `value.text` field is empty in buffered mode. Treat strings as borrowed until the next read or edit. A read across blocks uses a reusable copy buffer, so reserve `contents()` for operations that need the whole document. For line-by-line processing, borrow `let source = area.editor.display().source()` and advance from byte zero by `row.text.len + row.break_bytes` after each `source.line_at(byte)`. A zero break length marks the last line. Reacquire the source after edits.

`area.editor.line_count()` includes the empty final line after a trailing hard break. `area.editor.line_start(number)` returns the UTF-8 byte offset of a zero-based logical line, or null for an invalid number. After preparing the viewport, call `area.go_to_line(number, extend)` to reveal the line and place the caret at its start. Pass `true` to retain the selection anchor. Navigation returns `false` during IME composition or for a missing line.

Call `area.prepare(dc, &face, clip, row_gap, direction)` and `area.draw(rgb)` in the paint handler. Supply the viewport and gap in physical pixels. Route window events through `area.handle(ev, hwnd)`, repaint on `handled`, and use `changed` for committed edits. Use `focus()` and `blur()` as focus changes. Enable window IME while focused and pass `area.caret_rect()` to the window kit when positioning the candidate list. Call `invalidate()` before replacing the drawing surface or font and `free()` at shutdown.

The workbench's `preview.str` is editable session text. Its gutter and highlighting update as you type. Double-click a word to select it across soft wraps. Keep the button down and drag to extend the selection by whole words, including across hard line breaks. Ctrl+Left/Right moves by word across soft wraps, and Ctrl+Backspace/Delete erases to the same word boundaries. A hard line break takes one step. Page Up/Down moves the caret and scrolls the viewport, keeping one visual row of overlap when space allows. Hold Shift with the navigation keys to extend the selection. Tab leaves the editor. Run `strata test tests/textarea.str` for multiline paste, wrap and resize, undo, line joins, and IME composition.

At 8 KiB of displayed text, `TextArea` starts shaping a moving window of complete logical lines. It keeps extra rows above and below the viewport and shares overlapping rows as you scroll. Contiguous loading validates the UTF-8 and records sparse line starts about every 4 KiB. Edits update the affected blocks and shift later checkpoints. Long jumps use these checkpoints to recover document line numbers.

In this mode, `area.layout.bytes`, row byte offsets and logical line numbers cover document coordinates. Row indices, y positions, `area.scroll`, `layout.height` and `layout.width` describe the resident window. Use `area.layout.contains(byte)` before querying offscreen geometry. Set `area.full_layout = true` before preparing if you need exact dimensions for the entire document. Standalone `paragraph.Layout.shape` and `shape_faces` always measure the full source. A single very long logical line still incurs its full shaping cost.

For a single observed edit, the text area reshapes the affected logical lines and reuses the surrounding native glyph layouts. Undo, redo, and inline IME updates carry the same change information. For a width-only change, it keeps each logical line’s full shaping data and the range of widths that preserve its wrap points. When a line crosses that range, it recomputes the breaks and shapes only the new visual spans. During a large layout pass, repeated logical lines and identical wrapped spans can share the same native glyph analysis. The lookup table is local to that pass and checks the UTF-8 bytes, face identities and relative ranges before reusing an entry. Changes to the font, drawing context, direction or row gap require a fresh layout, as do multiple edits since the last layout or a simultaneous edit and width change.

Run `strata run examples/text_layout_bench.str` to measure repeated, mixed, numbered and styled documents up to one million lines. The numbered variant adds a unique suffix to every line. The styled variant adds bold keywords. The million-line numbered and buffered cases use identical text and exercise both storage modes. The benchmark reports buffer load and indexing, initial resident row count, first layout in a 320 × 360 pixel viewport, an indexed jump to the middle line including lookup and layout, median edit and reflow times over nine insertions, a resize to 480 pixels, and the median and worst of nine narrowing steps. Timings are in microseconds. Styled reflow includes shifting the supplied ranges. Document generation, disk I/O, painting and presentation are outside the measurement.

### Editable single-line fields

`kit.text.edit.Editor`, made with `edit.Editor.new(alloc, multiline)`, owns UTF-8 content, a selection anchor and caret, temporary IME composition, and 32 undo steps. Its `value.text` is the committed value and `display()` includes the current IME preview. History stores the removed and inserted UTF-8 bytes for each replacement, along with the selection and caret affinity. Single-line fields use a growable contiguous buffer. An insertion or deletion in the middle shifts the following bytes. An active IME preview uses a separate display buffer. Treat returned strings as borrowed until the next edit. Call `free()` when finished.

`kit.ui.textfield.TextField` supplies drawing and input. Route focused window events to `field.handle`, request a repaint when handled, and use `response.changed` to refilter results or validate committed text. Use the same logical bounds for `handle`, `draw`, and `caret_rect`. The latter returns physical coordinates for `App.set_ime_caret`. Enable inline IME while the field is focused and cancel composition on blur. The workbench search demonstrates the focus lifecycle.

Click or drag to position or select text. Double-click selects a word or a run of whitespace. Drag from that double-click to extend by whole words. Shift extends a selection, Ctrl+Left/Right moves by logical word, and Home/End moves to either end. Ctrl+A/C/X/V and Ctrl+Z/Y perform the usual selection, clipboard, and history operations. Pasting takes the first line and converts tabs to spaces. Long values scroll horizontally to keep the caret visible. Run `strata test tests/text_edit.str` for the editing and clipboard-format tests.

### Workbench UI kit

Build the [preferences workbench](examples/ui_workbench/src/main.str) with `strata build` in `examples/ui_workbench`. Use the Appearance page to switch themes and the Editor page to change the preview. Preferences live for the duration of the session.

Import `kit.ui.workbench as ui`. Keep one `ui.State` and one `ui.Painter` per window. Describe the visible controls as a slice of `ui.Control` values in tab order. Give each control a stable positive ID and bounds in logical pixels. The last control in the slice is on top when controls overlap. Use `ui.rect`, `take_top`, and `take_left` to divide the space.

Pass window events to `state.handle(items, ev, scale)`. Apply the action identified by `response.activated` when it is not null, and request a redraw when the response or application state changes. A control's `id` is optional: one without an id, such as a caption, is never hovered, focused or activated. `state.hovers(id)`, `focuses(id)`, `presses(id)` and `holds(id)` tell a renderer how to draw each control. Tab and Shift+Tab move focus, Enter activates, and Space activates on release. Disabled controls are skipped. A lost mouse capture cancels a press.

In the synchronous window paint handler, call `painter.begin(canvas)`, draw the background and controls with the same layout used for input, then call `painter.present(canvas)`. `ui.Theme {}` provides the dark palette and `ui.light_theme()` the light palette. Theme fields are RGB values. When finished, destroy the painter after its window closes. The current renderer targets the Windows software presenter.

For custom window chrome, import `kit.ui.chrome`. Call `chrome.titlebar(width, tabs_width)` with logical dimensions. Its layout supplies the app mark, identity, tabs, and caption-button bounds. Use `bar.set_drag_area` on creation, resize, and scale changes so tabs and caption buttons receive ordinary pointer input. Add the controls returned by `bar.button` to the same input list as the tabs, draw them with `chrome.draw_command`, and handle their actions through the window kit. The app supplies its mark, labels, and navigation. Use `painter.theme_choice` to draw a selectable preview of a palette.

For a compact desktop caption with a centered command field, use `chrome.workspace_bar(width)` or supply dimensions in logical pixels with `chrome.workspace_bar_sized(width, chrome.WorkspaceBarSize { height: 40, button_width: 46, field_width: 360, field_height: 28 })`. Use its `field` as a control's bounds, draw the caption with `bar.draw_workspace`, and position the content below `bar.bounds.h`. The field contracts as space runs out. The blank space on either side supports native dragging and double-click maximize. In the preferences workbench, click the field or press Ctrl+K, type part of a setting, and choose it with the arrow keys and Enter. Escape dismisses it.

Run the named control tests with `strata test tests/ui.str`. The repository's Cargo suite invokes the same file.

---

## Self-Hosting Milestones (`examples/` — 28 Milestones)

1. **`self_lexer.str`** — Strata tokenizer written in Strata.
2. **`self_eval.str`** — Pratt parser + Arena AST + tree-walking interpreter.
3. **`pe_inspect.str`** — Native PE32+ header inspector that parses its own `.exe`.
4. **`self_pe_gen.str`** — Pure-Strata x86_64 assembler + PE32+ linker (1,536B `.exe`).
5. **`self_compiler.str`** — End-to-end expression-to-PE32+ native compiler.
6. **`self_lang.str`** — Multi-statement imperative native compiler (`var`, `if`, `loop`).
7. **`self_fn_compiler.str`** — Multi-function recursive Win64 ABI compiler (`fib(10)`).
8. **`self_hello_compiler.str`** — `.rdata` string pool + 3-function `kernel32.dll` IAT console compiler.
9. **`self_extern_compiler.str`** — Dynamic `extern "kernel32.dll"` IAT/ILT/IDT generator.
10. **`self_multi_dll_compiler.str`** — Multi-DLL PE32+ linker (`kernel32.dll` + `user32.dll`).
11. **`self_struct_compiler.str`** — User-defined `type` structs & `p.field` codegen.
12. **`self_dag_compiler.str`** — Multi-module bottom-up DAG compiler (`use`/`up` + cycle rejection).
13. **`self_stage2_compiler.str`** — Unified Stage-2 multi-module + struct + Win32 console compiler.
14. **`self_cli_compiler.str`** — Disk project discovery (`walk_dir`) -> bottom-up PE32+ `.exe`.
15. **`self_loop_compiler.str`** — `std.glob` + `std.trie` lexer + `if`/`else`/`loop` PE32+ compiler.
16. **`self_manifest_compiler.str`** — Real `strata.toml` manifest-driven Stage-2 compiler + SHA-256 verification.
17. **`self_dll_compiler.str`** — Native Windows `.dll` compiler with Export Table loaded live via `std.dynlib`.
18. **`self_jit.str`** — Live in-memory W^X x86_64 JIT compiler (`VirtualAlloc` -> `PAGE_EXECUTE_READ`).
19. **`self_jit_callback.str`** — Bidirectional W^X JIT <-> Host callback bridge (`fn(i64) -> i64`).
20. **`self_repl.str`** — Incremental W^X JIT REPL evaluator with persistent 64 KB code arena.
21. **`self_typed_compiler.str`** — Stage-2 typed struct & tagged-union PE32+ compiler with static type errors.
22. **`self_opt_compiler.str`** — Stage-2 optimizing PE32+ compiler (constant folding + strength reduction).
23. **`self_coff_compiler.str`** — Pure-Strata AMD64 COFF `.obj` emitter, parser, and multi-object linker.
24. **`self_lib_compiler.str`** — Pure-Strata `!<arch>\n` COFF `.lib` static archive emitter & demand-driven linker.
25. **`self_iface_compiler.str`** — Pure-Strata Stage-2 PIC/ASLR-safe vtable fat-pointer dynamic dispatch compiler.
26. **`self_generic_compiler.str`** — Pure-Strata Stage-2 generic monomorphizing compiler with specialization cache.
27. **`self_closure_compiler.str`** — Pure-Strata Stage-2 closure & indirect-call `{ fn_ptr, env_ptr }` compiler.
28. **`self_regalloc_compiler.str`** — Pure-Strata Stage-2 live-interval linear-scan register-allocating compiler (0 spills).
