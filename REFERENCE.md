# Strata v1.7.0 — Language, Library & Tooling Reference

Factual inventory of what is available in Strata `v1.7.0` (native Windows x86_64 codegen and PE32+ linker). For exact semantics, edge cases, or full API signatures, inspect the compiler source (`src/`), `std/`/`kit/`, or run `strata doc`.

---

## 1. Lexical Elements & Literals

- **Comments**: `// line`, `/* nested block */`, `/// item doc`, `//! module doc`
- **Integers**: decimal (`42`, `1_000`), hex (`0xFF`), binary (`0b1010`), octal (`0o755`), `u64` range literals
- **Floats**: `3.14`, `1e-8`, `2.5e3`
- **Strings**: `"..."` (UTF-8 `str` = `[]u8`), escapes `\n`, `\r`, `\t`, `\\`, `\"`, `\0`, `\xHH`; raw strings `r"..."`, `r#"..."#`
- **Byte character**: `'a'` (`u8`), escapes `\n`, `\r`, `\t`, `\\`, `\'`, `\0`, `\xHH`
- **Booleans & null**: `true`, `false`, `null`
- **Loop labels**: `'label`
- **Keywords**: `up`, `use`, `extern`, `fn`, `type`, `let`, `var`, `threadlocal`, `if`, `else`, `loop`, `in`, `match`, `defer`, `errdefer`, `return`, `break`, `continue`, `try`, `catch`, `ok`, `err`, `as`, `true`, `false`, `null`
- **Contextual**: `snode`, `test`, `interface`, `packed`, `align`, `union`, `distinct`, `win64`, `com`

---

## 2. Types

### Primitives
`void`, `bool`, `i8`, `i16`, `i32`, `i64`, `u8`, `u16`, `u32`, `u64`, `f32`, `f64`, `str` (alias for `[]u8`)

### Compound & Pointer Types
| Syntax | Description |
| --- | --- |
| `*T` | Non-null pointer to `T` (8 bytes) |
| `?T` | Optional `T` or `null` (`?*T` and `?fn(...)` are 8-byte null-pointer niches; other `?T` are value + 1-byte tag) |
| `[]T` | Slice `{ ptr: *T, len: i64 }` (16 bytes); fields `.ptr`, `.len` |
| `[N]T` | Fixed-size array; `N` is a compile-time constant expression; field `.len` |
| `(A, B, ...)` | Tuple; accessed by `.0`, `.1`, ... or destructured with `let (a, b) = ...` |
| `T ! E` | Error union (`ok(v)` / `err(e)`, or `ok()` for `void ! E`) |
| `fn(A, B) -> R` | Function pointer (non-capturing): a function's name, a method's path (`Point.len`), a generic function with its type arguments (`double[i64]`) or told them by this type; foreign forms: `extern fn(...)`, `extern win64 fn(...)`, `extern com fn(...)`, C variadic `...` |

### User-Defined Types
- **Struct**: `type S = { a: i64 = 0, b: f32 }` (optional field defaults)
  - Layout modifiers: `packed`, `packed(N)`, `align(N)`, `union` (C-style overlay)
  - Bitfields: `flags: u32:3` (width in bits within the field's integer unit)
- **Choice / Tagged Union**:
  - Payload variants: `type Shape = | Empty | Circle(f64) | Rect(f64, f64)`
  - Plain / integer-backed choice: `type Kind: u8 = | A = 0 | B = 1`
    - Compiler-provided on plain choices: `Kind.count`, `Kind.from(n) -> ?Kind`, `Kind.parse(s) -> ?Kind`, `Kind.variants() -> std.iter.Variants[Kind]` (requires `use std.iter`), `k.name() -> str`, and `k as u8` (cast to integer)
- **Interface**: `type Reader = interface { fn read(self, buf: []u8) -> i64 }` (16-byte fat pointer `{ data, vtable }`; structural conformance via methods)
- **Alias**: `type Byte = u8`
- **Distinct**: `type Meters = distinct f64` (same representation and operators as base; distinct for type checking)

### Generics
- Type parameters with optional interface bounds: `type Box[T] = ...`, `fn f[T: Writer](x: T)`
- Value parameters (integer or `bool`): `type Ring[T, N: i64] = { data: [N]T }`
- Explicit instantiation: `Vec.new[i64](&mem.heap)`, `Box[i32] { ... }`, and as a value `double[i64]`, `pair[i64, u8]`, `Vec.push[i64]`; or inferred from the expected function type, `let f: fn(i64) -> i64 = double`
- In an expression, `f[A, B]` and `f[*u8]` are type arguments; `f[x]` with one name or value is an index unless `f` is a generic function

---

## 3. Declarations & Modules

- **Declaration order**: bottom-up within a module (items see only earlier declarations; mutually recursive functions are grouped in `snode name { ... }`)
- **Visibility**: Private to module by default; `up` lifts a declaration one stratum upward to direct importers (`up fn`, `up type`, `up let`, `up var`, `up use ...`).
- **Entry points & DLL exports**: executables require `fn main()` or `fn main() -> <int>` (zero parameters; integer return is the exit code). In `--dll` / `kind = "dll"` builds, every `up fn` in the entry module is exported from the DLL.
- **Imports**: `use a.b`, `use a.b as alias`, `up use a.b.Sym`
- **Globals**: `let NAME: T = expr`, `var NAME: T = expr`, `threadlocal var NAME: T = expr`
- **Functions & Methods**:
  - `fn name(a: T) -> R { ... }`
  - Type-associated methods: `fn Type.method(self: *Type, ...) -> R` (callable via `x.method(...)` or `Type.method(&x, ...)`; UFCS also resolves `x.f(...)` to module function `f(x, ...)`)
  - Foreign calling conventions: `extern fn`, `extern win64 fn`, `extern com fn`
- **Mutual recursion grouping**: `snode group { fn a() ... fn b() ... }`
- **FFI declarations**:
  - `extern "kernel32.dll" [win64|com] fn Name(p: T, ...) -> R`
  - `extern "dll" [conv] { fn ... }`
  - `extern "dll" var Name: T` (or `extern "obj" var ...` for object-file symbols)
- **Tests**: `test "description" { ... }` (executed by `strata test`); `test "description" expects panic("text") { ... }` passes only if it stops the program with a message containing the text, and runs in a process of its own; `test` before another item (`test use std.testing`, `test fn helper()`) makes it part of the file's tests, built only in the file's own test build (see §11)
- **Compile-time assertions**: `assert(cond)` at module level (evaluated during compilation)

---

## 4. Operators, Statements & Expressions

### Operators
- **Arithmetic**: `+`, `-`, `*`, `/`, `%`, unary `-`
- **Wrapping arithmetic**: `+%`, `-%`, `*%`
- **Bitwise**: `&`, `|`, `^`, `~`, `<<`, `>>`
- **Comparison**: `==`, `!=`, `<`, `<=`, `>`, `>=`
- **Logical**: `&&`, `||`, `!`
- **Assignment**: `=`, `+=`, `-=`, `*=`, `/=`, `%=`, `+%=`, `-%=`, `*%=`, `&=`, `|=`, `^=`, `<<=`, `>>=`
- **Memory & casting**: `&x` (address-of), `p.*` (dereference), `x as T` (cast), `a[i]` (index), `a[lo..hi]` / `a[lo..]` / `a[..hi]` / `a[..]` (slice)

### Control Flow & Statements
- **Bindings**: `let x = ...`, `var x: T = ...`, `let (a, b) = ...`
- **Conditionals**: `if cond { ... } else if ... { ... } else { ... }`, and `if` expressions
- **Loops** (optional `'label:` prefix; `break ['label]`, `continue ['label]`):
  - `loop { ... }` (infinite)
  - `loop cond { ... }` (while)
  - `loop i in start..end { ... }` (half-open integer range)
  - `loop x in iterable { ... }` and `loop i, x in iterable { ... }` (slices or any type with `fn next(self: *Self) -> ?T`)
- **Pattern matching**: `match expr { pat [if guard] => body, ... }` (statement or expression)
  - Patterns: `_`, integer literals, inclusive ranges `a..=b`, `bool`, `null`, variant patterns `Shape.Circle(r)` / `Circle(r)` / nested `Wrap(Inner(v), _)`, OR-patterns `A | B`
- **Deferred cleanup**: `defer stmt`, `errdefer stmt` (runs only on error return)
- **Error handling (`T ! E`)**: `ok(v)`, `ok()`, `err(e)`, `try expr` (propagates error; disallowed inside `defer`), `expr catch [|e|] { ... }`; unused error-union results are a compile error (`_ = expr` discards explicitly)
- **Optional narrowing (`?T`)**: flow-sensitive narrowing via `x != null` / `x == null` checks (including early-return guards) for non-address-taken variables, plus `match` on `null` and value bindings
- **Escape checking**: compile-time check preventing pointers, views, or collections referencing local storage or local-owned allocations from escaping via returns, globals, or out-parameters
- **Literals**: struct `S { a: 1 }`, array `[1, 2, 3]`, array repeat `[0; N]`, tuple `(a, b)`, anonymous non-capturing function `fn(x: i64) -> i64 { return x }`
- **Debug builds (`--debug`)**: emits CodeView/PDB debug info and enables runtime checks (slice/array bounds, integer arithmetic/negation/division overflow, shift-amount range, optional/null checks, misaligned integer-to-pointer casts, a `match` on a corrupt choice tag, and in `mem.heap` double frees, wrong-size frees and writes after a free, with fresh blocks `0xCD` and freed ones `0xDD`), with `debug_build() == true`; every stop writes the stack (`std.trace`)

---

## 5. Compile-Time Evaluation & Reflection

### Compile-Time Evaluation (`comptime`)
- **Evaluated at compile time**: module-level `let` initializers, array lengths (`[N]T`), array repeat counts (`[v; N]`), value generic arguments, reflection field indices, and module-level `assert(cond)`.
- **Capabilities**: runs an IR interpreter with `--debug` checks always active; supports locals, structs, arrays, slices, pointers into values, loops, recursion, and interface calls.
- **Restrictions**: cannot call `extern` functions, access module-level `var`, run effectful intrinsics, or return stack addresses; per-constant limits are `100,000,000` IR steps, call depth `1,000`, and `256 MiB` memory.

### Reflection (`type_info` & `std.reflect`)
- **Compile-time queries**: `sizeof(T)`, `alignof(T)`, `offsetof(S, field)`, `type_name(T)`, `field_count(S)`, `field_name(S, i)`, `field_offset(S, i)`, `field_size(S, i)`, `type_info(T) -> *reflect.TypeInfo` (read-only static metadata).
- **`std.reflect` descriptors**:
  - `Kind`: `Void`, `Bool`, `Int`, `Uint`, `Float`, `Pointer`, `Optional`, `Slice`, `Array`, `Record`, `Tuple`, `Overlay`, `Choice`, `ErrorUnion`, `Interface`, `Function`
  - `TypeInfo`: `kind`, `name`, `size`, `align`, `fields: []Field`, `variants: []Variant`, `elem: ?*TypeInfo`, `len`, `tag_size`, `tag_signed`, `flag_at`
  - `Field`: `name`, `offset`, `info`, `bit_offset`, `bit_width`; `Variant`: `name`, `tag`, `fields`
- **Dynamic value inspection (`Any`)**: `reflect.of(&x) -> Any`, `Any.field`, `Any.len`, `Any.element`, `Any.target`, `Any.variant`, `Any.int`, `Any.float`, `Any.bool`, `Any.text`, `reflect.bit_field`, `reflect.write(w, a)`, plus layout printers (`write_type_info`, `write_struct_info`, `write_type_summary`, `write_field_line`).

---

## 6. Built-ins & Compiler Intrinsics

### Global Built-ins
| Built-in | Signature / Form | Description |
| --- | --- | --- |
| `sizeof(T)` | `-> i64` | Size of type `T` in bytes |
| `alignof(T)` | `-> i64` | Alignment of type `T` in bytes |
| `offsetof(S, field)` | `-> i64` | Byte offset of `field` in struct `S` |
| `field_count(S)` | `-> i64` | Number of fields in struct `S` |
| `field_name(S, i)` | `-> str` | Name of field `i` of struct `S` |
| `field_offset(S, i)` | `-> i64` | Byte offset of field `i` of struct `S` |
| `field_size(S, i)` | `-> i64` | Byte size of field `i` of struct `S` |
| `type_name(T)` | `-> str` | Compile-time name of type `T` |
| `type_info(T)` | `-> *reflect.TypeInfo` | Read-only compile-time type descriptor |
| `debug_build()` | `-> bool` | `true` under `--debug`, constant-folded to `false` otherwise |
| `assert(cond)`, `assert(cond, "fmt {}", args...)` | `void` | Runtime check in functions (a failure shows the condition, the values it compared and the message); compile-time check at module level |
| `panic(msg)` | `void` | Abort with message, file, and line |
| `unreachable()` | `void` | Abort with file and line if reached |
| `sqrt_f64(x)` / `sqrt_f32(x)` | `-> f64` / `-> f32` | Hardware `sqrtsd` / `sqrtss` |
| `popcnt_u64(x)` / `ctz_u64(x)` / `clz_u64(x)` | `-> i64` | Bit count / trailing zeros / leading zeros |
| `simd_f64x2_{add,sub,mul,div}(dst, a, b)` | `void` | 128-bit SSE2 packed `f64` |
| `simd_i32x4_{add,sub}(dst, a, b)` | `void` | 128-bit SSE2 packed `i32` |
| `simd_f64x4_{add,sub,mul,div}(dst, a, b)` | `void` | 256-bit AVX packed `f64` |
| `simd_f32x8_{add,sub,mul,div}(dst, a, b)` | `void` | 256-bit AVX packed `f32` |
| `simd_i32x8_{add,sub}(dst, a, b)` | `void` | 256-bit AVX2 packed `i32` |

### Compiler-Backed `std` Built-ins
- **`std.fmt`**: `fmt.print`, `fmt.println`, `fmt.write(writer, ...)`, `fmt.format(alloc, ...)` — compile-time checked format strings: `{}` and `{:[[fill]align][0][width][.precision][x|X|b|o]}` (`<`, `>`, `^`; `{{` / `}}` escapes)
- **`std.bits`**: `bits.shl`, `bits.shr`, `bits.rotl`, `bits.rotr`
- **`std.atomic`**: `load`, `store`, `exchange`, `compare_exchange`, `fetch_add`, `fetch_sub`, `fetch_and`, `fetch_or`, `fetch_xor`, `fence`, `spin_hint`
- **`std.cpu`**: `cpuid_into`, `xcr0`, `cycles` (`rdtsc`), `prefetch` (`prefetcht0`)

---

## 7. Standard Library (`std`)

| Category | Modules |
| --- | --- |
| **Memory & Allocation** | `std.mem` (`Allocator` interface, `HeapAllocator`/`mem.heap`, `PageAllocator`, `Arena`, `LocalAllocator`, `CoTaskAllocator`), `std.mmap`, `std.stack` (custom stack execution) |
| **Collections** | `std.vec` (`Vec[T]`), `std.map` (`StrMap[V]`), `std.set` (`StrSet`), `std.deque` (`Deque[T]`), `std.heap` (`Heap[T]`), `std.ring` (`RingBuf[T]`), `std.pool` (generational `Pool[T]`), `std.bitset` (`BitSet`), `std.buf` (`ByteBuf`) |
| **Algorithms & Iteration** | `std.iter` (`Iterator[T]`, `Variants[T]`), `std.algo`, `std.sort`, `std.hash` (FNV-1a, CRC32, xxHash64, MurmurHash3), `std.rand` (SplitMix64, XorShift64*, shuffle) |
| **Strings, Formatting & Parsing** | `std.str`, `std.utf8`, `std.fmt` (`StringBuilder`, checked formatting), `std.cli`, `std.path`, `std.log` |
| **Binary & Numerics** | `std.bin` (LE/BE reader/writer), `std.bitstream`, `std.bits`, `std.math`, `std.u128`, `std.simd`, `std.reflect` (`TypeInfo`, `Any`) |
| **Concurrency** | `std.sync` (threads, SRWLock mutex), `std.atomic`, `std.chan` (bounded MPMC `Chan[T]`), `std.spsc` (lock-free SPSC ring) |
| **OS, I/O & Networking (Win32)** | `std.io`, `std.fs`, `std.net` (TCP/UDP), `std.iocp` (IOCP event loop), `std.pipe` (Named Pipes), `std.proc` (child processes), `std.env`, `std.dynlib`, `std.time`, `std.date`, `std.term`, `std.clip`, `std.reg`, `std.sys`, `std.cpu` |
| **Raw Windows Bindings** | `std.win32` (core kernel32/user32), `std.windows` (`std.windows.Win32.*`, generated from `windows-sys 0.61.2`) |

---

## 8. First-Party Kits (`kit`)

| Kit | Modules |
| --- | --- |
| `kit.audio` | `audio_buffer`, `channels`, `clock`, `convert`, `core`, `dataconv`, `decoder`, `device`, `effects`, `encoder`, `engine`, `filter`, `flac`, `gen`, `graph`, `graph_nodes`, `job`, `mixer`, `mp3`, `paged_buffer`, `resample`, `resource`, `ring`, `source`, `source_base`, `spatial`, `tween`, `util`, `wasapi`, `wav` |
| `kit.compress` | `crc`, `deflate`, `gzip`, `huffman`, `lz`, `lz4`, `tar`, `zlib` |
| `kit.crypto` | `aes`, `blake2`, `chacha`, `ct`, `ed25519`, `hkdf`, `hmac`, `jwt`, `sha2`, `sha3`, `totp`, `x25519` |
| `kit.data` | `asn1`, `cbor`, `codec`, `csv`, `ini`, `json`, `msgpack`, `pem`, `protobuf`, `toml`, `xml` |
| `kit.ds` | `astar`, `bloom`, `btree`, `bvh`, `dijkstra`, `dsu`, `ecs`, `fenwick`, `flow`, `graph`, `interval_tree`, `kdtree`, `lru`, `mpmc`, `quadtree`, `roaring`, `segtree`, `slotmap`, `trie`, `workdeque` |
| `kit.math` | `bigint`, `complex`, `geom`, `linalg` (`Vec2`/`Vec3`/`Vec4`/`Mat4`), `stats`, `growth` (`classify`, `at_most`: how measured cost grows with size) |
| `kit.media` | `bmp`, `png`, `wav` |
| `kit.net` | `dns`, `http`, `https`, `url`, `ws` |
| `kit.physics` | `pogo`, `world` |
| `kit.pixelbuffer` | `buffer` (`Pixels`, `PixelBuffer`), `presenter` |
| `kit.text` | `atlas`, `blocks`, `case`, `cmap`, `diff`, `edit`, `font`, `fontbook`, `glob`, `glyph`, `grapheme`, `grapheme_data`, `lex`, `lines`, `markdown`, `paragraph`, `regex`, `rope`, `runs`, `semver`, `table`, `typography`, `uuid` |
| `kit.ui` | `chrome`, `controls`, `textarea`, `textfield`, `textinput`, `workbench` |
| `kit.vk` | `api`, `dispatch`, `loader` |
| `kit.window` | `app`, `clipboard`, `event`, `frame`, `icon`, `ime`, `keys`, `paint`, `raw_mouse`, `run`, `sys` |

---

## 9. Project Manifest (`strata.toml`)

A manifest contains `[package]`, `[dependencies]`, `[workspace]`, or a combination:
- **`[package]`**: `name`, `version`, `kind` (`"exe"` | `"gui"` | `"dll"` | `"kit"`), `entry` (programs only), `stack` (optional thread stack size in bytes, programs only)
- **`[dependencies]`**: `kit_name = "exact_version"`
- **`[dev-dependencies]`**: `kit_name = "../folder/of/the/kit"`, a kit used from its folder while neither is released; such a package is not installed or packed
- **`[workspace]`**: `members = ["dir1", "dir2"]`

---

## 10. CLI & Tooling (`strata`)

All commands accept `--quiet` / `-q`.

| Command | Purpose |
| --- | --- |
| `strata new <name> [--kit]` | Scaffold a program or kit project |
| `strata build [file.str] [-o <out>] [--gui] [--dll] [--obj] [--debug] [--stack <size>] [-p <member>]` | Compile to PE32+ exe/gui/dll or COFF `.obj`; `--debug` enables runtime checks |
| `strata run [file.str] [--debug] [--stack <size>] [-p <member>] [-- args...]` | Build and execute |
| `strata test [file.str] [name] [--debug \| --both] [--list] [--json] [--update] [--no-cache] [--timeout <s>] [--mutant <n>] [--stack <size>] [-p <member>]` | Run `test "..."` blocks, or those whose name contains `name`: a failure or crash is one test's and the rest run; a test using a module `var` or expecting a stop runs alone; files in parallel |
| `strata check [file.str] [--json] [-p <member>]` | Typecheck without codegen |
| `-` as the file of `build`, `run`, `test`, `check` | Source from standard input, as `stdin.str` here (`build -` needs `-o`) |
| `strata kit install [folder] \| pack [folder] \| list [-o <out>]` | Manage installed kits |
| `strata where` | Show toolchain, kit store, and project paths |
| `strata fmt <file.str> [--write\|-w] [--check]` | Format source canonically |
| `strata lint <file.str>` | Check file and emit hints (currently: `redundant_snode`) |
| `strata doc <file.str \| folder> [--all] [-o <out.md>] [--into <file.md>]` | Generate Markdown API docs |
| `strata bench <file.str> [--runs <n>]` | Measure binary size and run time over `n` runs |
| `strata lsp [--lint]` | Language Server Protocol server (diagnostics, hover, definition, references, completion, signature help, inlay hints, document symbols, formatting, rename, code actions) |
| `strata symbols <file.str>` | Emit JSON symbol outline |
| `strata ir <file.str> [--debug]` | Print optimized Strata IR |
| `strata disasm <file.str> [--debug]` | Disassemble compiled x86_64 machine code |
| `strata dump <file.str> [--dll]` | Show sections, imports, exports, and symbols |
| `strata inspect <file.exe\|dll>` | Inspect any Windows PE32+ binary |
| `strata link <a.obj> <b.obj>... [-o <out.exe>]` | Link AMD64 COFF object files |
| `strata ar create <out.lib> <a.obj>... \| list <in.lib>` | Create or list COFF archives |
| `strata rails [level] [--check...] [file.str] [options]` | Start rails (`strata-rails.exe`, beside the compiler; built and released with it, and refusing another build's compiler) with these arguments; with neither a level nor a check it lists them |
| `strata version [--build]` (`-V`, `--version`) | Print compiler version, or with `--build` the build (`help`, `-h`, `--help` for usage) |

### Environment Variables
- `STRATA_HOME` — overrides the toolchain root (`std/` and `kit/` location)
- `STRATA_KITSTORE` — overrides the installed-kits store directory

### Repository Generator Scripts (`tools/`)
- `gen_windows.py` / `windows_batch.py` — Win32 bindings generator (`std.windows`)
- `gen_vk.py` / `check_vk.py` — Vulkan bindings generator/checker (`kit.vk`)
- `gen_graphemes.py` — Unicode grapheme table generator (`kit.text.grapheme_data`)

## 11. Testing

### Writing tests

- A test is `test "name" { ... }`, at the top level of any file. A test of one module sits in that module's file, after its code under a `Tests` heading; a suite that spans modules is a file of its own in `tests/`.
- `test "name" expects panic("text") { ... }` passes only if the program stops while it runs, with what it printed containing `text`: a failed `assert`, a `panic`, or a check of a `--debug` build. It runs in a process of its own; a program run on its own, outside `strata test`, skips it.
- A test that bounds how work grows counts the work (comparisons, nodes visited) rather than timing it, and may assert the shape of its growth with `kit.math.growth` (`growth.counts_at_most(sizes, counts, growth.Growth.NLogN)`) instead of a fixed limit.
- `test` before any other item makes it part of the file's tests: `test use std.testing`, `test fn helper() -> i64`, `test type`, `test let`, `test var`, `test extern`. Every build except the file's own test build drops the file's tests and these items when it reads the file, so a program that imports the module never loads what its tests use. In the file's own test build they are a module of their own, after every other: it sees all of the file's items, private ones too, and the file's imports, and may import a module that imports the file (the tests of `std/fs.str` use `std.testing`, which uses `std.fs`). The rest of a library file keeps the name an import gives it (`std.fmt`), so `fmt.write` and `atomic.fetch_add` reach the compiler's own forms. A `test` item cannot be `up`, nor be a member of an `snode`.

### Asserts that explain themselves

A failed `assert(cond)` writes, to standard error, the place and the condition as written, then the value of each operand of a comparison in it, lined up, and stops the program:

```text
engine.str:32: assert(failed(error_of(s.start())) == core.AudioErr.InvalidOperation) failed
    failed(error_of(s.start())):    InvalidArgs
    core.AudioErr.InvalidOperation: InvalidOperation
```

- Shown: numbers, `bool`, `str`, a choice whose variants carry nothing (by its variant's name), and a `?T` of one of these (what it holds, or `null`). Not shown: pointers, records and other values, and literals (already in the condition).
- Each operand is worked out once, before the comparison; `&&` and `||` stop where they would. `a && b` shows its first false part; `a || b` shows every part. An assert may span lines.
- `assert(cond, "format {}", args...)` adds a message in `std.fmt`'s form (the module must `use std.fmt`).
- An assert in a module of `std`, or one run while compiling, says only its first line. The tests of a `std` file explain themselves in full.
- To compare an error, give it back as a value: `?E` compares only with `null`, so a helper gives the error or `null`, and another stops the test when there is none:

```strata
fn error_of[T](r: void ! T) -> ?T {
    r catch |e| { return e }
    return null
}

fn failed(x: ?core.AudioErr) -> core.AudioErr {
    if x == null { panic("it succeeded where an error was expected") }
    return x
}

test "an engine without a device cannot start, and a sound seeks" {
    assert(failed(error_of(e.start())) == core.AudioErr.InvalidOperation)
    assert(error_of(s.seek_to_pcm_frame(123)) == null)
}
```

### `std.testing`

| Name | What it gives |
|------|---------------|
| `testing.alloc` | An allocator over the heap that keeps each block's size beside it. A free or resize at another size stops the test, naming both sizes; a block freed twice stops it; a block not given back by the end of the test fails it, with the count and bytes. It may be given blocks and take them back on any thread. Functions that hand back arena-style results (with a NUL after text) take an arena over it: `var arena = mem.Arena.new(&testing.alloc)` then `defer arena.destroy()`. |
| `testing.temp_dir() -> str` | A folder of the test's own, made empty when first asked for: removed when the test passes, kept and named when it fails. |
| `testing.expect_output(name, got)` | Compares `got` with `tests/expected/<file>/<name>.txt`, line by line; a difference fails the test at the first line that differs. `strata test --update` writes `got` as the expected output instead. |
| `testing.fixture(path) -> str` | A file read from the project's root, reported as the test's (in `--json`'s `fixtures`); a changed fixture runs the test again even when it passed before. |

A test runs in its project's root folder, so fixtures are named as the repository names them.

### `--debug` stops

A `--debug` build checks integer results, division, shifts, indexes, views used after their collection changed, collections used from two threads, pointer alignment, and choice tags; `mem.heap` checks every free and resize, fills fresh blocks with `0xCD` and freed ones with `0xDD`, and keeps the last 64 freed blocks back to catch a write after the free. Every stop (these checks, `panic`, `unreachable`, a failed `assert`) then writes the stack, innermost first, as the file and line of each frame's statement; code the compiler inlined shows its own line and then the line of the call.

### The runner

| Behaviour | Detail |
|-----------|--------|
| One process a file | A file's tests run in one process, one after another. A test announces itself as it starts and passes; when the process stops (a failed `assert`, a crash, a time limit), the test running then has failed and a new process carries on from the next. |
| Running alone | A test that expects a stop, or that reaches a module-level `var` of the program (or of the file tested, even in `std`) through direct calls, runs in a process of its own. |
| Time | A test running past 10 seconds is reported while it runs; one running past `--timeout` (120 seconds unless given) has failed. |
| Output | `test name ... ok` (or `ok (cached)`, `FAILED`) as each test ends, with what it printed; the failures again at the end; then `N test(s) passed.` or `N passed, M failed.` (exit status 1), with `K filtered out` and `(N cached)` when there are any. |
| Choosing | `strata test` runs every file of the project here, in parallel, reporting in their order; `strata test file.str` one file; a second argument (or a lone one not ending `.str`) runs the tests whose name contains it. |
| Builds | Release by default; `--debug`; `--both` runs release then `--debug`, naming the build beside each test. |
| `--list` | Lists the tests instead of running them. |
| `--json` | One line of JSON a test, and nothing else on standard output: `{"name", "file", "mode", "result", "cached", "time_ms", "output", "failure", "fixtures"}`, with `"reached"` when the program records the points of its code each test reaches; a file that did not build gets a line of its own. |
| `--mutant <n>` | The test programs are told they are mutant `n` (`std.testrun.mutant`, an `i64`, so `n` is 0 to 9223372036854775807; 0, the default, is the program as written). For a tool, such as rails' `mutate`, that builds every mutant into one program behind a switch through a pass over the IR. |

### Caches

- Each file's test program is kept in the system's temporary folder (`strata-test-cache`), one for each file and build, and built again only when the compiler, the build or a source file it is made from has changed. Source from standard input counts as one file.
- A test that passed is not run again while its program and the fixtures it read are unchanged; it is reported `ok (cached)`, before the tests that run. Only passes are kept.
- `--no-cache` builds and runs everything; `--update` runs everything.
- Passes are kept for each `--mutant` apart, so a mutant never reuses the passes of the program as written.

### Room for mutation testing

`std.testrun` holds what a tool's pass over the IR needs to test the tests (rails' `mutate`):

| Name | What it is |
|------|------------|
| `testrun.mutant` | The mutant this run was given (`--mutant n`), read when the program starts; 0 for the program as written. A mutation point compares it with its own number. |
| `testrun.reached` | `?*u8`, one byte a point of the code, set by a pass when a test reaches the point; null when nothing records. After each test the runner is told which were set (`--json`'s `"reached"`), and they are cleared. |
| `testrun.reached_count` | How many points `reached` holds. |

### `cargo test`

`cargo test --release` runs the compiler's own Rust suites and, through `tests/strata_suites.rs`, `strata test --both` on every file of `tests/`, `std` and `kit` that has a `test` block. A test kept in Rust tests the compiler itself (what it refuses, the IR, machine code and files it writes, its commands and its speed), and says why in its first line.
