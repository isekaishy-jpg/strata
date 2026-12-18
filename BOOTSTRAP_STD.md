# The Standard Library for Bootstrapping

Strata's compiler is written in Rust. Before it can be written in Strata, the standard library has
to give a compiler what it needs, as fast as a compiler needs it. This document lists what that is,
worked out from what the compiler uses today, and designs the parts that need a design: type
descriptions, equality, hashing and hash maps, numbers as text, and the speed of what `std` already
has.

This document is the design. It says what Strata has today, what the compiler needs, what other
languages do, the design, the decisions taken, and the milestones that build it.

## What it is for

- **A compiler written in Strata.** Hare's plan for its own self-hosting put it in three steps: a
  compiler in C, then *enough standard library to support a compiler*, then the compiler in Hare.
  This is the second step for Strata.
- **Full builds stay fast.** Strata has no incremental compilation and does not plan it: every
  build compiles everything, which is fast because the compiler is (a median example builds in
  0.37 s; 320 000 dense lines in 31 s, linearly). A compiler written in Strata keeps that only if
  what it leans on hardest, its hash maps and its equality, is as fast as hand-written code.
- **One way.** The language's type machinery has grown in eight places (below); what is added here
  goes through one of them, the type description, and adds no new kind.

## What Strata has today

Read from `std/` and `src/` on 2026-12-16.

**Type descriptions.** `type_info(T)` gives a `*reflect.TypeInfo`: a record of `T`'s kind, size,
alignment, fields (name, offset, description, bit field), variants (tag and payload fields),
element, length, tag size and where an optional keeps its flag (M288, designed in M261). The
compiler writes one read-only blob of descriptions, only for the types asked for and those they
reach, laid out as `std/reflect.str`'s own declarations say, found by name.

- `std.reflect` holds both the description types with `Any`'s navigation, which need nothing,
  and printers, which need `std.io`: so all of it sits above `io`.
- Descriptions exist only in the built program: the compile-time interpreter refuses `type_info`.
- Only `std.fmt` imports `std.reflect`; outside tests `type_info` is called in two places.
- Walking a description is 8 times slower than hand-written code to print a record, and 16 times
  slower to compare two.
- The optimizer folds reads of constant read-only data, but not a word holding an address inside
  the blob: M288 left those words as loads, an omission of the implementation, not a rule (M272
  folds the function addresses in an interface's read-only table).
- `str` is `[]u8`: a description cannot tell them apart, because the types are the same; every
  `[]u8` is described as `str`. A distinct type is described as its base: the checker erases
  distinct types, so `type_info(Meters).name` is `f64`.
- Text inside a printed value keeps its control bytes and invalid UTF-8 as they are (BUG 271).

**Eight ways of working with types.** Compile-time evaluation (module `let`s, array lengths,
value generic arguments, module `assert`); the built-in queries `sizeof`, `alignof`, `offsetof`,
`type_name`, `field_count`, `field_name`, `field_offset` and `field_size`; `type_info`;
`reflect.Any`; generics; and three special cases in the checker: format strings, the choice
helpers (`count`, `name`, `parse`, `variants`) and the values a failed `assert` shows.

**Collections.** `Vec[T]` (`new`, `reserve`, `try_reserve`, `push`, `pop`, `slice`, `clear`,
`free`), `StrMap[V]` and `StrSet` (text keys only, copies of them owned), `Deque`, `Heap`,
`RingBuf`, `BitSet`, `Pool`, `Spsc`, `Chan`; `sort.quicksort` (not stable); `algo`'s searches.

**Measured against the Windows C runtime (`msvcrt.dll`).**

| Operation | `std` | C runtime |
|---|---|---|
| Compare 4 KiB (`str.eq` / `memcmp`) | 383 ms | 25 ms |
| Copy 4 KiB (`mem.copy_bytes` / `memcpy`) | 77 ms | 29 ms |
| Copy 1 MiB | 90 ms | 91 ms |
| Sort 1M `i64` (`quicksort` / `qsort`) | 96 ms | 109 ms |
| Search 1 MiB for 16 bytes (`str.index_of` / `strstr`) | 81 ms | 70 ms |
| 200 000 lines (`io.println_i64` / one buffered write) | 1006 ms | 0.04 ms |

`utf8.is_valid` checks 197 MB a second; `StrMap` inserts a 16-byte key in 268 ns and finds one in
131 ns, hashing a byte at a time. Floats print with 15 digits, so `0.1 + 0.2` prints as `0.3` and
does not read back as itself, and there is no float parsing.

## What the compiler needs

What the compiler (44 397 lines of `src/`, unit tests left out) uses from Rust's standard library,
by capability, against Strata's `std`. Lines were counted by pattern, so they are approximate:

| Capability | Lines | Strata's `std` |
|---|---|---|
| Growable array | 2260 | `Vec`: **missing** appending a slice (about 198 lines), inserting and removing at an index, `truncate`, `resize`, `retain`, `last`, `contains` |
| Owned text, building text | 1046 | `fmt.StringBuilder`, text in arenas: present |
| Formatting | 957 | `fmt.format`, checked formats: present; slow (description walk) |
| Paths | 426 | `std.path`: present |
| Text search, split, trim | 361 | `std.str`: present but for **last index of** |
| Hash map | 301 | **missing** for keys other than text (`StrMap` only) |
| Bit operations | 163 | `std.bits`, `std.math` (`popcnt`, `ctz`, `clz`), `std.bin`: present |
| Checked, wrapping, overflowing arithmetic | 106 | wrapping (`+%`): present; **checked missing** |
| Hash set | 82 | **missing** for keys other than text |
| Threads, atomics, channels | 81 | `std.sync`, `std.atomic`, `std.chan`: present |
| Console | 66 | `std.io`: present; **unbuffered**, **no standard input**, **output not a `Writer`** |
| UTF-8, characters | 60 | `std.utf8`: present |
| Files | 58 | `std.fs`: present but for **a file's full path** and **its modification time** |
| 128-bit integers | 55 (51 signed) | `U128`: unsigned only; **signed missing** |
| Character classes | 48 | **missing** as public functions |
| Floats as bits, as text | 45 | `math.f64_to_bits`: present; **exact text missing** |
| Stable sort | 36 | **missing** |
| Time | 21 | `std.time`: present |
| Ordered map and set | 19 | not needed: a hash map and a sort (decision 8) |
| Environment | 18 | `std.env`: present |
| Double-ended queue | 17 | `std.deque`: present |
| Dedup, retain, binary search | 15 | `algo`'s searches: present; dedup and retain are loops |
| Processes | 10 | `std.proc`: present; **one command string, standard output only, no timeout** |
| Integer parsing | 9 | `parse_i64`, `parse_hex`: **missing** other widths, bases and parsing a prefix |
| Float parsing | 1 (the lexer's literals) | **missing**, and must be exact |
| Buffered output | 7 | **missing** |

**Not needed from `std`:** closures (1410 lines), iterator adapters (1243) and `Option`/`Result`
combinators (495) are Rust's idioms, written in Strata as loops, narrowing and `catch`; `Box`,
`Rc` and `Cell` (278) become arenas, pools and indices.

**Equality and hashing in particular.** The compiler derives equality on 77 types and compares
`Ty` on about 108 lines; it derives hashing on 9, and its 336 hash-map and set uses have 34 key
types: integers and identifiers (about 150 uses, one kind), text and paths (about 150, another),
and about 15 compound types (about 40 uses: tuples such as `(ModuleId, String)`, and records). Of
what Rust derives, printing (175 types), defaults (31) and copying (185 and 60) Strata covers
already; equality and hashing it does not.

## What other languages do

**Equality, hashing and hash maps**, among Strata's near peers:

- **Go**: `==` is built in for structs whose fields are all comparable (slices are not); the
  compiler generates a hash function per key type, beside a slower generic one, driven by type
  information, for interfaces and reflection, which must give the same answers; maps are built in.
- **Odin**: `==` is built in for "simply comparable" structs (a dynamic array makes one not);
  maps are built in.
- **Zig**: a library: `std.meta.eql` and `std.hash.autoHash` walk `@typeInfo` at compile time.
  `autoHash` hashes raw bytes when a type has a "unique representation" and refuses slices as
  ambiguous; `meta.eql` compares slices by pointer. `HashMap` takes a context of a hash and an
  equality function, `AutoHashMap` builds one, `StringHashMap` is apart.
- **Hare**: none: "much like C: DIY", criticised for it; its own compiler wrote a map.

**Numbers as text.** Go parses floats exactly with Eisel–Lemire and prints the shortest text that
reads back exactly with Ryu; Zig has `fmt.parseFloat`.

**Compilers written in themselves.** Zig's replaced an 80 000-line C++ compiler, built from
source through a checked-in WebAssembly build and a 4000-line converter to C; its data-oriented
design (fields in arrays of their own, an intern pool, array hash maps) used a third of the memory.
Go 1.5's compiler was machine-translated from C, then cleaned up, and built by Go 1.4. V builds
from a checked-in C translation of itself. Odin is not self-hosted; in 2021 its author said it
would not be before 1.0.

What they learned:

1. **Everyone who has equality and hashing has a fast path for plain bytes** (Zig's unique
   representation, Go's fixed functions) beside the general case.
2. **Text and slices are decided on purpose, and differently.** Go compares strings by content and
   refuses slices; Zig compares slices by address and keeps text maps apart.
3. **Hash and equality must agree**, and are designed together: Go gives NaN a random hash.
4. **A compiler needs hash maps keyed by numbers and tuples.** Hare's own compiler wrote one.
5. **Exact float text is a solved problem**, with fast published algorithms.

## The design

### Type descriptions are the one mechanism

Everything about a type is its description; what needs to know a type reads it.

- **`std.reflect` is split.** The description types (`Kind`, `Field`, `Variant`, `TypeInfo`) and
  `Any`'s navigation move to a module at the bottom of `std` that imports nothing, so any module,
  `std`'s lowest included, can read a description. The printers move up into `std.fmt`, their
  only user.
- **Descriptions are readable when compiling.** The compile-time interpreter builds them as
  compile-time values, so constants and module `assert`s can use them.
- **The compiler loads the bottom module itself** when a program uses `type_info`, as it loads
  `std.trace` for a `--debug` program, and finds it as part of `std`, not by its file's name.
- **The built-in queries are reads of a description.** `type_name(T)` and the `field_*`
  queries give way to `type_info(T).name`, `.fields.len`, `.fields[i].offset` and the rest;
  `sizeof`, `alignof` and `offsetof` stay, used everywhere and known from C.
- **Descriptions keep distinct types.** A distinct type is described as itself, with its base,
  not erased to the base: `Meters` is `Meters`, so what walks descriptions can treat it apart.
- **Bytes are told from text where it matters, by opting in.** `str` stays `[]u8`, and an
  unmarked byte slice is text: it prints as quoted text, with control bytes and invalid UTF-8
  escaped as Strata writes them. Binary data that should print as numbers and serialise as an
  array is declared `std`'s `Bytes`, a `distinct []u8`, converted to and from `[]u8` with `as`
  for nothing. Equality and hashing compare both by contents, so they do not need the
  difference. Odin, Hare, Go and Rust make text a type apart from bytes, which also lets text
  promise valid UTF-8; Zig does not, and its formatting and JSON disagree for it. Strata opts
  in for now: no need has been shown for the promise, and a type apart can follow later without
  breaking code that uses `Bytes`.

### A comparison plan in each description

Of everything that walks descriptions, two operations are hot: equality and hashing (every
hash-map lookup, every comparison of records in a compiler). Printing, a failed `assert`'s values
and the choice helpers are cold, and keep walking descriptions.

For the hot two, the compiler adds to each description a **plan**: a short list of steps, written
once per type, in the read-only descriptions.

- **Fixed-width steps** over the bytes that matter, adjacent fields merged and padding left out:
  compare or hash 8, 4, 2 or 1 bytes at an offset.
- **Special steps** for what bytes alone get wrong: a float (`0.0` equals `-0.0`, and they hash
  alike), a slice or `str` (by its contents), an optional (whether it holds a value, then the
  value), a choice (the tag, then that variant's plan); a special step points at the
  description of what it compares.
- A type whose plan is one run over all its bytes is *plain*: compared and hashed as raw bytes.

Measured on a record of an `i64`, a `u8`, padding, a `str` and two `i32`s, two million equal
comparisons: walking the description 237 ms, a plan of byte runs 49 ms, **a plan of fixed-width
steps 40 ms**, written by hand 13 to 16 ms. A plan is constant data, which the optimizer folds in
a generic `eq[T]` once it folds the descriptions' own pointers (below); unrolling a loop whose count
it knows then turns the plan into the comparisons a person would write.

### Equality, hashing and hash maps

In the bottom module, on the plans:

- `eq[T](a: *T, b: *T) -> bool` and `hash[T](a: *T) -> u64`, agreeing by construction: equal
  values hash alike.
- Slices and text compare and hash by their contents, pointers by their address, floats by
  their value. An overlay and an interface cannot be compared: refused when compiling.
- **`==` and `!=` on records, tuples, arrays and choices call `eq`**: the compiler routes them to
  the bottom module, as it routes a failed `assert` to `std.assertion`, and holds no comparison of
  its own. As in Go and Odin, the cost of `a == b` grows with the value compared.
- `HashMap[K, V]` and `HashSet[K]` in `std`, open addressing with backward-shift deletion as
  `StrMap` has, taking their allocator when made, keys by value, using `eq[K]` and `hash[K]`.
- **`StrMap` and `StrSet` stay**, as the maps that own copies of their text keys, so that a key
  need not outlive the map; a `HashMap[str, V]` holds its keys as views. Zig's `StringHashMap`
  leaves copying and freeing keys to its callers, a known source of mistakes, and Zig keeps
  `BufMap` to own them.

### Numbers as text

- **Exact float parsing** (Eisel–Lemire, with a slow path for the hard cases) and **the shortest
  text that reads back exactly** (the Ryu family), their tables of powers of ten computed when
  compiling, as M298 asks, not pasted in.
- **`{}` prints a float as that shortest exact text**: `0.1 + 0.2` prints `0.30000000000000004`,
  where it printed `0.3`, as Rust prints by default. `{:.N}` keeps a fixed number of decimals.
- **Integers of every width and base** (`0x`, `0b`, `0o`, `_` separators), and parsing from the
  start of a longer text, giving the value and how much was read: what a lexer needs.

### Integers

- **`I128`**, signed, beside `U128` in the same module, with the same methods.
- **Checked arithmetic**: `add`, `sub`, `mul` and `neg` for each integer type returning `?T`, null
  when the exact result does not fit: what constant folding needs, without the `--debug` trap.

### Collections, text and files

- **`Vec`**: `extend` (append a slice), `insert` and `remove` at an index, `swap_remove`,
  `truncate`, `resize`, `retain`, `last`.
- **A stable sort**, `sort.stable`, taking an allocator for its buffer; `quicksort` stays the fast
  one, the two told apart by what they promise.
- **Character classes** (`is_digit`, `is_alpha`, `is_alnum`, `is_space`, `is_hex`, `is_ident_start`,
  `is_ident`), **`str.last_index_of`**, **`str.strip_prefix` and `str.strip_suffix`** giving `?str`
  (the Rust code uses them on 51 lines), and **comparing ASCII text without regard to case**.
- **A file's full path** (`fs.full_path`), **a file's modification time** (the compiler's cache
  and the kit store go by it), and **UTF-16 to UTF-8 and back** made public from what `std.fs`
  does inside.
- **No ordered map in `std`** (decision 8): where the order of a map's keys shows in the output,
  the keys are sorted when they are written, as Go programs do, Go's maps having no order.
  `kit.ds.btree` stays for whoever needs a map kept in order as it changes.
- **A file opened for reading in parts and seeking** waits for rails' exact engine, which emulates
  a program's files and ports last; the compiler and the tools read and write whole files.

### Processes, standard input and standard output

What the test runner, the kit store and rails' command use, function by function:

- **A command as a list of arguments**, quoted for Windows by the rules `env.args` already reads
  them back with, so that a path with a space or a quote in it arrives as one argument. Today a
  command is one string the caller quotes.
- **Standard error captured apart from standard output**, and **standard input fed to the
  child**; today `capture` collects standard output only, and the child's errors go to the
  parent's.
- **A working directory and environment variables for the child.**
- **Killing a child, and waiting for it with a time limit**: the test runner stops a program that
  runs past its limit. Today a `Child` can only be waited for.
- `capture` reading straight into the buffer it returns, not a byte at a time into a `Vec` and
  then copied again.
- **Standard input read**: all of it, an exact count, a line. `strata build -` reads its program
  from it and the language server its messages; nothing in `std` reads it today but the test
  harness's own code.
- **Standard output and standard error as `Writer`s**, so that `io.Buffered` can be put over them
  and `fmt` write to them.
- **`eprintln` writing its line and newline in one call.** It makes two today, so another
  thread's text can land between them, as it would in a test runner printing from workers.

### The speed of what is there

Without changing what any function does:

- **Comparing and copying bytes** a word at a time, and copies of a medium size as `memcpy`
  makes them: `str.eq` is 15 times slower than `memcmp` on 4 KiB today, `copy_bytes` 2.5 times
  slower than `memcpy`.
- **UTF-8 validation** taking plain ASCII 8 bytes at a time.
- **`StrMap` hashing** words, not bytes.
- **Buffered output through a writer the program makes**, `io.Buffered` over any `Writer`,
  flushed when the program says: as Go (`bufio`) and Zig (which since 0.15 requires one) have it,
  so that what a program writes is when it is written. Zig's users forget to flush, so the
  documentation shows `defer w.flush()` beside every example.

### The optimizer's part

- **Unrolling a loop whose count it knows and which is small.** A generic `eq[T]` over a plan
  becomes the plan's comparisons, straight.
- **Folding a word in the descriptions that points into them** as the descriptions' address plus
  an offset, as M272 folds a method's address from an interface's table: reaching a plan from
  `type_info(T)` goes through such a word, and so does a special step's description. M288 left
  these words as loads by omission; the plans were first designed around that as if it were a
  rule, which it was not (2026-12-16).

### What does not change

- No new construct is added. The surface changes in two places only: `==` reaches records,
  tuples, arrays and choices, routed to `std` (decision 2), and `type_name` and the `field_*`
  queries give way to reads of a description (decision 7). An unrolled loop with typed fields and
  a compile-time `if` was weighed (as M261 weighed it) and is held back, to be taken up only if a
  measured hot path is one the plans and the unrolling cannot make fast.
- `fmt`, `assert` and the choice helpers keep working as they do; they may move onto
  descriptions later, each when there is a reason.

## Decisions (2026-12-16)

1. **Bytes and text are told apart by opting in.** `str` stays `[]u8`; `std.mem` gives
   `Bytes = distinct []u8` for binary data, beside `mem.copy_bytes` and `mem.alloc_bytes`, in a
   module `std.fmt` already imports (no near peer has a module-level bytes type to follow: Go's
   is the built-in `[]byte`); descriptions keep distinct types. A text type apart
   from bytes, with a promise of valid UTF-8, waits for a need.
2. **`==` on records, tuples, arrays and choices calls the bottom module's `eq`**, routed by the
   compiler; a type that cannot be compared is refused when compiling.
3. **`StrMap` and `StrSet` stay**, owning copies of their text keys; `HashMap` holds keys by value.
4. **Slices and text compare and hash by their contents**; pointers by their address.
5. **`{}` prints a float as the shortest text that reads back exactly**; `{:.N}` keeps a fixed
   number of decimals.
6. **Output is buffered by a writer the program makes and flushes**, not behind its back.
7. **`sizeof`, `alignof` and `offsetof` stay; `type_name` and the `field_*` queries give way** to
   reads of a description.
8. **`std` has no ordered map**: keys are sorted where their order shows; `kit.ds.btree` stays.

## Milestones

1. **Type descriptions reshaped** (`std/reflect.str` split, `src/comptime/`, `src/ir.rs`,
   `src/sema.rs`, `std/fmt.str`): the bottom module and `fmt`'s printers, which write control
   bytes and invalid UTF-8 escaped (BUG 271); descriptions as compile-time values, keeping
   distinct types; `Bytes`; the module loaded by the compiler; plans in descriptions.
2. **Equality, hashing and hash maps** (the bottom module, `std/`, `src/sema.rs`, `src/opt.rs`):
   `eq` and `hash` by contents (decision 4), `==` routed to `eq` (decision 2), `HashMap` and
   `HashSet` beside `StrMap` and `StrSet` (decision 3), and the unrolling of a loop of known small
   count, measured against hand-written comparison; `type_name` and the `field_*` queries
   replaced by reads of a description (decision 7).
3. **Numbers as text** (`std/str.str` or a module of its own, `std/fmt.str`, `std/io.str`): exact
   float parsing, `{}` printing the shortest exact text (decision 5), integers of every width and
   base, parsing a prefix.
4. **Integers and collections** (`std/u128.str`, `std/math.str`, `std/vec.str`, `std/sort.str`,
   `std/str.str`): `I128`, checked arithmetic, `Vec`'s operations, the stable sort, character
   classes, `last_index_of`, `strip_prefix` and `strip_suffix`, comparing without regard to case.
5. **Files and Windows text** (`std/fs.str`, `std/mem.str`): a file's full path and modification
   time, UTF-16 and UTF-8.
6. **The speed of `std`** (`std/mem.str`, `std/str.str`, `std/utf8.str`, `std/map.str`,
   `std/io.str`): comparing, copying, UTF-8, map hashing and `io.Buffered` (decision 6), each
   measured against the C runtime before and after.
7. **Processes and standard input and output** (`std/proc.str`, `std/io.str`): commands as lists
   of arguments, standard error and standard input, a working directory and environment, killing
   and time limits; reading standard input; standard output and error as `Writer`s; `eprintln` in
   one write.

## Sources

- Zig: "Zig's HashMap" parts 1 and 3 (openmymind.net); `std/hash_map.zig` and
  `std/array_hash_map.zig`; "Goodbye to the C++ Implementation of Zig" (ziglang.org);
  "Zig Is Self-Hosted Now, What's Next?" (kristoff.it).
- Go: `runtime/alg.go`; proposals 54670 and 21195; "comparable" (the Go blog); Go 1.5's release
  notes, "Go, from C to Go" and "The Go compiler in Go"; `strconv`'s `atofeisel.go` and
  `ftoaryu.go`.
- Odin: "How to compare structs with dynamic arrays" (forum.odin-lang.org); its FAQ; Ginger Bill
  on self-hosting, and "String Type Distinctions" (gingerbill.org, 2024).
- Text and bytes: Hare's `strings/utf8.ha` (`toutf8`, `fromutf8`); "Zig's lack of a string type
  & invalid values" (ziggit.dev); Zig's `std/fmt.zig` (`{s}`).
- Output buffering: "os.Stdout is not buffered?" (golang-nuts), Go issue 36619; Zig 0.15's
  reader and writer interfaces (dev.to, openmymind.net, bkataru.bearblog.dev).
- Float printing: Rust internals, "0.1 + 0.2 = 0.30000000000000004"; Go's `strconv` (precision -1).
- Hare: "Hare's path to a self-hosting toolchain", "High-level data structures in Hare"
  (harelang.org); "Criticizing Hare language approach for generic data structures" (ayende.com).
- V: its README and "The V language now compiles itself in 0.09 seconds".
- Measurements in this document: Strata 1.8.0 on Windows 10, against `msvcrt.dll`, 2026-12-15 and
  2026-12-16.
