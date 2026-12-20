# Strata Language Specification (v1.0)

**Strata** is a compact, modern systems programming language targeting native Windows x86_64.
It owns its entire compiler stack — lexer, parser, semantic analyzer, monomorphizer, IR optimizer, x86_64 GPR/XMM register allocator & machine-code generator, Intel-syntax disassembler, AMD64 COFF `.obj` emitter & multi-object linker, and Windows PE32+ EXE/DLL linker with full 64-bit ASLR — hosted in Rust with **zero external dependencies**.

## Design Pillars

1. **One Feature Per Concept** — No C++ sprawl, no duplicate mechanisms:
   - **Bindings**: `let` (immutable) and `var` (mutable), including tuple destructuring `let (a, _, c) = expr`.
   - **Functions & UFCS**: Single `fn` construct for free functions, method-style UFCS (`a.add(b)` -> `add(a, b)` or `add(&a, b)`), first-class function pointers (`fn(i64, i64) -> i64`), and zero-cost inline anonymous `fn(...) -> ... { ... }` literals. Every function is a value: a free function by its name (`apply(double, 3)`), a method by its path (`Point.len`, `geo.Point.len`), a generic one given its type arguments (`double[i64]`, `map_body[T, U]`, `first[*u8]`) or told them by the function type it is expected to have (`let f: fn(i64) -> i64 = double`). Brackets after a name are type arguments when there is more than one or one is a type that could not be an index; a single name or value in them is an index, unless what it follows is a generic function. No classes, no `impl` blocks.
   - **Types**: One `type` keyword for structs (`{ ... }` with optional default field values), byte-packed structs (`packed { ... }`), tagged unions (`| A | B(T)`; a choice whose variants carry nothing may give them values and the integer type they are held in, `type Kind: u32 = | A = 1 | B = 7 | C`, unwritten values counting on from the one before and the first from 0, the tag otherwise as small as holds them; `Kind.B as u32` is 7, a number becomes a variant only through `Kind.from(n) -> ?Kind`, never a cast, and a choice crosses into foreign code, in a signature or a record one reaches, only with its integer type written; such a choice is also a list of its variants: `Easing.count` is how many there are, `e.name()` a variant's name, `Easing.parse(s) -> ?Easing` the variant of a name, and `loop e in Easing.variants()` walks them in order, with `std.iter`, holding them all so it allocates nothing, so menus, help text and configuration follow the type when a variant is added; a variant or method of the same name the choice declares itself comes first), aliases, and distinct types (`type Meters = distinct f64`: the base type's representation and operators, so `Meters + Meters` is `Meters`, but not interchangeable with the base or another distinct type; a literal takes the type it is given, one made from an array is indexed and written as an array is, methods may be declared on it, `as` converts to and from anything with the same base, and one whose base is an integer indexes arrays); plus lightweight tuples `(A, B)` with `.0`/`.1` indexing.
   - **Control Flow**: One `loop` keyword (`loop {}`, `loop cond {}`, `loop i in a..b {}`, `loop x in slice {}`, `loop i, x in slice {}`; an array is looped over through a slice of it, `loop x in arr[0..arr.len] {}`, which reads it in place; `loop x in it {}` over an iterator, a value whose type has `fn next(self) -> ?T` (`std.iter.Iterator[T]` as an interface), which is the loop `loop { let x = it.next()  if x == null { break }  body }`: a variable after `in` is advanced in place, so a later loop goes on where an earlier one stopped, a call or other temporary is held by the loop, `loop i, x in it` counts the steps, and anything that is not a slice, a range or an iterator is refused), expression-capable `if`/`else`, and exhaustive `match` expressions with or-patterns (`1 | 2`, `A | B`) and patterns inside a variant's values (`Wrap(Inner(v)) =>`, `Pair(0, _) =>`; a plain name there binds the value unless it names one of the value's variants), a match being exhaustive when the arms for each variant cover all its values together (a choice, `bool` or `?T` inside by its cases, any other type only by `_` or a name); a choice whose variants carry values compares with `==` and `!=` against one that carries none (`s == Shape.Empty`), testing for one variant without a `match`.
   - **Cleanup**: `defer` executes deterministically in LIFO order on every scope exit (`return`, `break`, `continue`, `try` error propagation, or fallthrough). `errdefer` runs only when the function returns an error (`return err(e)`, `try`, or returning an error union that holds one), in the same LIFO order as the `defer`s around it, to undo the earlier steps of a function whose later step failed; a scope left any other way drops its `errdefer`s. It is allowed only in a function that returns an error union, and not inside a `defer`.
   - **Errors**: Value-based error unions `T ! E` with `ok(v)`, `err(e)`, `try expr`, and `expr catch |e| { ... }`. An action that can fail but has nothing to hand back returns `void ! E`, and succeeds with `ok()`. A bug is not an error to handle: `assert(cond)`, `panic(message)` and `unreachable()` stop the program, writing the file and the line (and `panic`'s `str` message) to the standard error and ending with exit code 1, in every build. `panic` and `unreachable` are statements that never finish, so like `return` they may end a function that returns a value, a `catch` handler or a branch; `unreachable()` marks a path that never runs, such as the end of a function whose every case returns. When compiling, a constant that reaches either is an error naming the chain of calls.
   - **Optional values**: a value that may be missing is `?T`, for any `T`; a failure with a reason stays `T ! E`, and the two combine (`?T ! E`: a lookup that can also fail). A `T` is accepted where a `?T` is expected, `null` is the empty value of every `?T` and of nothing else, and `x == null` / `x != null` ask which. A `?T` is used as its `T` only once a check has settled it: after `if x == null { return }` (or `break`, `continue`, `panic`, `unreachable()`, anything that leaves), inside `if x != null { ... }`, across `&&` and `||` as the condition reads, in the body of `loop x != null { ... }`, after `assert(x != null)`, and after an `if` whose every branch leaves `x` checked. This *narrowing* applies to locals, parameters and module-level `let`s; a field or a `var` global is copied to a local first, an assignment ends it until the next check, and so does taking the variable's address. `match` takes a `?T` apart: `match x { null => a, v => b }`. Two `?T`s, or a `?T` and a `T`, are not compared with `==` (compare with `null`, then the value), except pointers, where a `*T` and a `?*T` compare as addresses. `??T` keeps its levels apart, and a check narrows one level. A `catch` where a `?*T` or `?fn` is expected may yield `null`. `*T` always points at something and function types are always callable; `?*T` and `?fn` are the ones that may be null, so dereferencing, indexing or calling one, or casting it to a `*U`, needs a check first. `?*T` and `?fn` are held as the bare pointer, null being 0; any other `?T` is the value followed by a one-byte flag, padded to the value's alignment (`?i64` takes 16 bytes). An empty slice made from nothing (`mem.view(p, n)` with `p` null) points at its type's alignment, never at an allocation: freeing it does nothing and growing it with `mem.heap_realloc` allocates.
   - **Escape check**: no pointer, view or collection leaves the function that owns what it points into. A value is followed through `let`s, assignments, records (field by field for a local), arrays, interface values and calls, using a summary of each function saying which of its parameters its result may point into, worked out for the whole program. What points into a local's storage (`&x`, `&x.f`, an array's `x[a..b]`), or into memory a local owns (what a local arena hands out, a view of a local collection's buffer taken through its address, such as `v.slice()`), may not be returned, stored in a global, or stored through a parameter where the caller can reach it. Returning the local itself is allowed: a collection taken out of a function takes its memory along, and so does a pointer read straight out of one of its fields. An address kept as an integer is not followed when it is stored. Not followed either: stores a called function makes through its parameters, memory reached through a new allocation, and calls through function values.
   - **Generics**: Monomorphized `[T]` parameters on `fn` and `type` (structs & tagged unions) with automatic call-site type inference; a generic function given its type arguments, or told them by the function type it meets, is a function value like any other. A parameter whose bound is an integer type or `bool` takes a value instead of a type (`type Ring[T, N: i64] = { items: [N]T }`, `fn sum[N: i64](a: [N]i64)`): written as a number, `true`/`false` or the name of a constant (`Ring[i64, 64]`, `Ring[u8, SIZE]`), read from an argument's array length when not written, usable as a value and an array length in the body, and part of the instance, so `Ring[i64, 64]` and `Ring[i64, 128]` are different types.
   - **Built-in Testing**: First-class `test "name" { ... }` blocks and `assert(cond)` executed via `strata test`. A test declared `test "name" expects panic("text") { ... }` passes only if the program stops while it runs, with what it printed containing `text` (a failed `assert`, a `panic`, a check of a `--debug` build); running to its end or stopping with other words fails it. It runs in a process of its own, and the stop it was declared to make is not printed when it passes; a test program run on its own, outside `strata test`, skips it. `test` before another item (`test use std.testing`, `test fn helper()`, `test type`, `test let`, `test var`, `test extern`) makes it part of the file's tests: a build that is not the file's own test build drops its tests and these items, so a program that imports the module never loads what its tests use. In the file's own test build they are a module of their own, after every other, which sees all of the file's items, private ones too, and its imports, and so may import a module that imports the file (the tests of `std/fs.str` use `std.testing`, which uses `std.fs`). A `test` item cannot be `up`, and is not part of an `snode`. `std.testing` gives what a test may ask for: `&testing.alloc`, an allocator that stops a free or resize at a size other than the block's and fails a test that leaves blocks behind (with their count and bytes), and may be given blocks and take them back on any thread; `testing.temp_dir()`, a folder of the test's own, removed when it passes and kept and named when it fails; `testing.expect_output(name, got)`, compared with `tests/expected/<file>/<name>.txt` line by line, a difference failing the test at the first line that differs; and `testing.fixture(path)`, a file read from the project's root and reported as the test's (in `--json`'s `fixtures`). A test runs in its project's root folder. A failed `assert` writes `file:line: assert(cond) failed` to standard error, as the condition is written, then the value of each operand of a comparison in it, lined up under their names, and stops the program. A literal is not repeated; numbers, `bool`, `str` and a choice whose variants carry nothing (by its variant's name) are shown, and a `?T` of one shows what it holds or `null`; a pointer, a record and other values are not shown. Each operand is worked out once, before the comparison, and `&&` and `||` still stop where they would; `a && b` shows its first false part, and `a || b` every part, since each was worked out, at any depth (`(x > 1 && y > 2) || z == 3`). `assert(cond, "format {}", args...)` adds a message in `std.fmt`'s form after the values (the module must `use std.fmt`). An assert in a module of `std`, or in code run while compiling, says only the first line.
2. **Bottom-Up Visibility Direction**:
   - **Architectural (Module DAG)**: Every declaration is module-local by default. `up` lifts an item strictly **one stratum upward** to direct importers (`use mod`). Items never leak transitively; intermediate layers must explicitly re-lift (`up use mod`). Cyclic module graphs are rejected.
   - **DLL Exports**: When building a Windows `.dll` (`strata build --dll`), `up fn` items in the top stratum are automatically exported in the PE32+ Export Directory Table.
   - **Lexical (Define-Before-Use)**: Each module is checked in declaration order. A function can call itself. A named `snode` groups function definitions at one position. Members can call one another in any order, including through generic functions. An snode may contain independent functions, helpers, or several cycles. Each member has its ordinary module-level name and its own `up` visibility. The group name labels the declaration for readers and tooling.
3. **Native Windows Systems Programming & Hardware Intrinsics**:
   - Direct Win64 FFI via `extern "kernel32.dll" fn ...`, `extern "ws2_32.dll" fn ...`, `extern "user32.dll" fn ...`, and `extern "obj" fn ...` (cross-COFF object linking), with calling conventions on functions and function types (`extern fn`, `extern win64`, `extern com`): see *Calling foreign code*.
   - Raw pointers, never null: `*T` to one thing and `^T` into a row of them (*Pointers: one thing, or a row*, below; `?*T` and `?^T` are the ones that may be null: see *Optional values*), fat-pointer slices `[]T` (`str` = `[]u8`), fixed arrays `[N]T` (including named const lengths), `sizeof(T)`, `alignof(T)`, `offsetof(S, field)`, explicit `as` casts (a float cast to an integer type truncates toward zero, stops at the type's limits, and turns NaN into zero; a fixed array of numbers is cast to one of the same length, `v as [3]f64`, each element as the number would be). An integer literal must fit the type it is given, in any base and with its sign; one written to set particular bits of a signed type is cast, as in `0x80000000 as i32`. Integer `+`, `-` and `*` are not meant to overflow: where the compiler can work the answer out and it does not fit, that is a compile error, and a `--debug` build stops the program at any other overflow and names the file and line. Arithmetic that is meant to wrap round is written `+%`, `-%`, `*%` (and `+%=`, `-%=`, `*%=`), which are never checked, and bitwise compound assignments (`&=`, `|=`, `^=`, `<<=`, `>>=`).
   - Atomic operations: `std.atomic` gives `load`, `store`, `exchange`, `compare_exchange`, `fetch_add`, `fetch_sub`, `fetch_and`, `fetch_or` and `fetch_xor` on integers of 1, 2, 4 or 8 bytes, pointers (`*T`, and `?*T` or `?fn`, held as the pointer) and `bool` (the `fetch_` ones on integers), `fence` and `spin_hint` (`pause`), each naming an `atomic.Order` known when compiling (`Relaxed`, `Acquire`, `Release`, `AcqRel`, `SeqCst`). The compiler makes each one instruction (`mov`, `xchg`, `lock xadd`, `lock cmpxchg`, or a `lock cmpxchg` loop for AND, OR and XOR) that the optimizer never moves, merges or removes.
   - The processor's instructions: a function of `std` that the processor does at once (`math.sqrt`, `abs`, `copysign`, `floor`, `ceil`, `trunc`, `round`, `round_even`, `fma`, `popcnt`, `ctz`, `clz`) has a body in Strata, which is what it means, and is that instruction in a built program, giving the same for every input. SSE2 SIMD (`simd_f64x2_add`, `_sub`, `_mul`, `_div`; `simd_i32x4_add`, `_sub`) and AVX SIMD (`simd_f64x4_*` and `simd_f32x8_*` add, sub, mul and div; `simd_i32x8_add`, `_sub`), each taking the destination, left and right pointers.
   - The processor: `std.cpu` gives `can_run()`, whether the processor has what every program needs (a program asks that itself before `main`; an object file another linker links does not); `features()`, a record of the extensions the processor has and the system enables (SSE2 to SSE4.2, POPCNT, LZCNT, BMI1/2, AES-NI, PCLMUL, SHA, RDRAND, RDSEED, ADX, MOVBE, CMPXCHG16B, AVX, AVX2, FMA, F16C, AVX-512 F, BW and VL, each AVX one only where XCR0 says the system saves its registers, and the maker's name), read from `cpuid` on the first call and kept; `cpuid(leaf, subleaf)` and `xcr0()` themselves; `cycles()` (`rdtsc`); and `prefetch(p)` (`prefetcht0`). The compiler makes `cpuid`, `xgetbv`, `rdtsc` and `prefetcht0` one instruction each, which the optimizer never merges or removes; a prefetch changes nothing a program can see, so the optimizer keeps what it knows of memory across one. None runs when compiling. Test `features()` before using the AVX SIMD intrinsics.
   - Built-ins are written as calls and are listed in one table in the compiler (`src/builtins.rs`), which editor completion reads: `sizeof`, `alignof`, `offsetof`, `type_info`, `assert`, `panic`, `unreachable`, the intrinsics above, and the `std.bits` and `std.atomic` functions the compiler provides. `type_info(T)` gives a `*reflect.TypeInfo`, a read-only description of `T` written into the program when compiling, only for the types asked for and the types they reach: its kind, name, size and alignment, a record's fields with their names, offsets and descriptions (and a bit field's bits), a choice's or error union's variants with their tags and values, an array's, slice's, pointer's or optional's element, an array's length, where an optional keeps whether it has a value, a distinct type's base, and a comparison plan. A type's name and its fields are read from it (`type_info(T).name`, `.fields[i].offset`); `type_name` and the `field_*` queries were retired for it. The compiler loads `std.reflect` for it, and it is read when compiling too, in constants, array lengths and module `assert`s. `std.reflect`'s `Any` is a value seen through its description (`reflect.of(&x)`), walked with ordinary loops over `a.info.fields` and with `field`, `element`, `target` and `variant`, read with `int`, `float`, `bool` and `text`; `fmt.write_any(w, a)` writes any value, so one procedure prints every type. `==` and `!=` compare records, tuples, arrays and choices, through `std.reflect`'s `eq`: by their type's plan, text and slices inside them by their contents, pointers by their address, floats by their value (`0.0` equals `-0.0`), padding left out; an overlay or interface, or a value holding one, is refused when compiling, and `str` itself is compared with `str.eq`. `reflect.hash` hashes alike what `eq` finds equal, and `std.map`'s `HashMap[K, V]` and `std.set`'s `HashSet[K]` hold keys of any type `==` compares. Formatted output is built on it: `fmt.print("n = {}, hex {:x}", n, n)`, `fmt.println`, `fmt.write(w, ...)` into any `io.Writer` and `fmt.format(alloc, ...)` for a new string take a format written in the call and any number of values of any type, and the compiler checks the format against them: as many places as values, and each place's format fit for its value. A place is `{}` or `{:[[fill]align][0][width][.decimals][type]}`: `x`, `X`, `b` and `o` write an integer in base 16, 2 or 8, `.N` a float with `N` decimals (rounded), a width pads (numbers to the right, anything else to the left, unless `<`, `>` or `^` says), and `0` pads a number with zeros after its sign; `{{` and `}}` are braces. Text is written as it is; inside a record or array, quoted, as `fmt.write_any` writes it. A float with no decimals given is written as the shortest text that reads back as it, by its own width (`0.1`, `0.30000000000000004` for `0.1 + 0.2`, `0.1` for an `f32` 0.1, `1.5e-7`, `-0`); `{:.N}` keeps `N` decimals. `std.num` reads floats exactly (the nearest, ties to even) and integers of every width and base (`parse_f64`, `parse_f32`, `parse_int[T]`, and `_prefix` forms that read from the start of a longer text); its table of powers of five is computed when compiling. `str` is `[]u8`, and a description cannot tell them apart. A built-in's name followed by `(` is the built-in; a function of the same name is called as `(name)(...)`.
   - Targets Console `.exe`, GUI `.exe` (`--gui`), native `.dll` (`--dll`), and AMD64 COFF `.obj` (`--obj`) with PE32+ `.reloc` `DIR64` base relocations and `HIGH_ENTROPY_VA | DYNAMIC_BASE | NX_COMPAT` (`0x8160`).
   - A program starts at `main` in its entry module, which takes no parameters and returns nothing or an integer of any width. The integer is the program's exit code; a `main` that returns nothing exits with 0.

### Function groups

```strata
snode parity {
    up fn even(n: u64) -> bool {
        if n == 0 { return true }
        return odd(n - 1)
    }

    fn odd(n: u64) -> bool {
        if n == 0 { return false }
        return even(n - 1)
    }
}
```

A later function in this module can call `even(4)` or `odd(3)`. A direct importer can call `module_alias.even(4)`. Ordinary functions that the group calls must appear above the group. Calls between members use ordinary function calls and deep mutual recursion can consume stack space.

Run `strata lint file.str` to check the file and see optional style hints. The `redundant_snode` hint identifies groups whose members work in their existing order without the wrapper. An earlier member calling a later one makes the group useful, even when the call goes only one way. Generic bodies are checked conservatively because other modules can instantiate them. The `redundant_cast` hint marks a cast to the type the value already has, such as `x as i64` where `x` is an `i64`; a cast in a generic function or a generic type's method is left alone, since it may change the type for some instantiations. The `catch_is_try` hint marks `catch |e| { return err(e) }` in a function whose error type is `e`'s, which is `try`. In an editor, each hint comes with a fix, except a `catch` whose handler holds a comment, which the fix would delete. Hints exit successfully. Type and syntax errors still fail the command.

Start the editor server with `strata lsp --lint` to display these hints beside the errors and warnings `strata check` finds, which the server shows with or without `--lint`. The **Remove the snode wrapper** quick fix edits only the selected group and preserves its members and comments.

## Optimizer & Backend Pipeline

- **IR Passes**: what is never reached is dropped first (tree shaking), then the program is walked once, callees first (`src/inline.rs`): each function is optimized, has what it calls written into it where that pays, and is found pure or not, shown by `strata ir`. A function's own passes (`src/opt.rs`): tail calls, stack slots kept in registers, constants and branches folded, repeated calculations and loads done once across blocks (`src/once.rs`), what does not change moved out of loops, small loops unrolled, dead code removed. A pure call with constant arguments is worked out when compiling (`src/known.rs`). Then bytes joined and loops that copy or clear widened (`src/joined.rs`), addresses stepped (`src/stepped.rs`), choices made with no branch (`src/choices.rs`), jump tables, and the blocks laid out (`src/layout.rs`).
- **Codegen**: Register assignment from exact value lifetimes (`src/codegen/regalloc.rs`). Values are taken in order of loop-weighted use and each gets a register none of its conflicts holds. A function may write over `RAX`, `RCX`, `RDX`, `R8`–`R11` and `XMM0`–`XMM11` and saves the others it uses (`RBX`, `RSI`, `RDI`, `R12`–`R15`, `XMM12`–`XMM15`). Functions are written callees first, so a value needed after a call may stay in any register the function called does not write. Windows has a call keep `XMM6`–`XMM11` too: a call of foreign code is taken to, and a function that foreign code calls saves them. A record of at most four numbers, at most two of them not floats (`?T`, `str`, a slice, a pair, `T ! E`, four `f32`), comes back with each in a register of its own (`RAX`, `RDX`, `XMM0`–`XMM3`; `src/given.rs`), any other through a hidden pointer. `RBP` is kept for the frame only where the frame is reached often. Parameters stay in the registers they arrive in when they can, and call arguments are moved into place in an order that loses none. Every assignment is checked independently before code is emitted, and every instruction as it is. A loop's question is written at its bottom, and an innermost loop is placed so that its jumps cross no 32-byte boundary and, where it is short, so that it is in one cache line.

## Standard Library (`std/`)

What every program and the language itself need; domain, format, protocol and algorithm libraries, cryptography among them, are in `kit/`. The list is written by `strata doc std --into SPEC.md` from each module's `//!` documentation:

<!-- begin: strata doc std -->
- `algo`: Pure-Strata monomorphized generic slice algorithms with zero-cost function-pointer callbacks.
- `assertion`: What a failed `assert` prints, to standard error: the line `file:line: assert(text) failed`, then the values its condition compared, then the message given to it, and the program stops.
- `atomic`: Atomic operations: reads, writes and read-modify-writes of a value that other threads may be using at the same time, each done in one indivisible step.
- `bin`: Zero-copy little-endian & big-endian binary Reader and dynamic Writer, for integers, `f32` and `f64` (as their IEEE 754 bits), bytes, strings and LEB128.
- `bits`: Shifts and rotations defined for every amount, the high half of a product, the quotient of a number of two words, and a number's bytes turned round.
- `bitset`: Compact 64-bit word-packed BitSet accelerated by hardware popcnt/ctz.
- `bitstream`: Variable-width bit-level stream reader & writer (`BitReader` / `BitWriter`).
- `buf`: Growable contiguous streaming byte buffer (`ByteBuf`) for network & IPC framing.
- `chan`: Generic thread-safe bounded MPMC channel (`Chan[T]`) backed by native Windows `SRWLOCK` and `CONDITION_VARIABLE` primitives (`kernel32.dll`).
- `cli`: Structured CLI flag & positional argument parser.
- `clip`: Native Windows clipboard text utility backed by `user32.dll` and `kernel32.dll`.
- `console`: What goes to a standard stream and comes from it, where the stream is a console.
- `cpu`: What the processor running the program can do, and three of its instructions.
- `date`: Native Windows UTC wall-clock (`GetSystemTime`), proleptic Gregorian calendar math (Howard Hinnant's O(1) civil/days conversion), Unix epoch conversion, and ISO-8601 `"YYYY-MM-DDTHH:MM:SSZ"` formatting & parsing.
- `deque`: Generic dynamically growable double-ended queue (`Deque[T]`) backed by a power-of-two ring buffer.
- `dynlib`: Native Windows Dynamic Library Loader (`LoadLibraryW` / `GetProcAddress` / `FreeLibrary`).
- `env`: Native Windows command-line arguments, environment variables, and process control.
- `fmt`: Formatted output and a growable `StringBuilder`: `fmt.print("n = {}", n)` writes each value through its type's description, with the format checked against the values when compiling.
- `fs`: Native Windows file I/O built on std.win32 + std.mem with defer & error unions.
- `hash`: The hashes a hash table needs: FNV-1a 64-bit, CRC32, xxHash64, MurmurHash3_x64_128, and keyed SipHash-2-4 against chosen keys.
- `heap`: Generic binary Heap[T] priority queue with custom comparator callback.
- `io`: Console I/O built bottom-up on std.win32.
- `iocp`: Native Windows I/O Completion Ports (IOCP) async event loop.
- `iter`: The iteration protocol.
- `log`: Structured leveled logger built on std.fmt, std.time, and std.io.
- `map`: Hash maps, open addressing with backward-shift deletion: `StrMap[V]`, from text to `V`, which owns copies of its keys, and `HashMap[K, V]`, from any `K` `==` can compare to `V`, which holds its keys by value (a `str` key as a view).
- `math`: Floating-point and integer math and bit counting, the floating-point results the same bits on every machine, in every build and when compiling (SPEC.md, "Floating point").
- `mem`: Manual memory allocation (Win32 HeapAlloc / VirtualAlloc), structural Allocator interface, and Arena bump allocator.
- `mmap`: Native Windows zero-copy memory-mapped files via CreateFileMappingA / MapViewOfFile.
- `net`: Native Windows TCP & UDP networking built directly on ws2_32.dll.
- `num`: Numbers as text, and text as numbers, exactly: floats as the shortest text that reads back as them (`format_f64`, `format_f32`), floats read to the nearest (`parse_f64`, `parse_f32`), and integers of every width and base (`parse_int[T]`).
- `path`: Windows-native path manipulation (handles both '\' and '/').
- `pipe`: Native Windows Named Pipes IPC (`\\.\pipe\...`) built on `kernel32.dll`.
- `pool`: Generic O(1) generational handle pool (`Pool[T]`) for ECS, scene graphs, and GUI widgets.
- `proc`: Native Windows child processes: a command as a list of arguments, quoted as `env.args` reads them back; its standard streams inherited, piped or sent nowhere; its working directory and environment; waiting with a time limit, killing, and capturing its output and errors apart.
- `rand`: Fast deterministic SplitMix64 + XorShift64* PRNG and generic Fisher-Yates shuffle.
- `reflect`: Types described when compiling: `type_info(T)` gives `T`'s `TypeInfo`, and an `Any` is a value seen through its description, walked with ordinary loops, so one procedure can read any value.
- `reg`: Native Windows Registry reader backed directly by `advapi32.dll`.
- `ring`: Generic power-of-two circular RingBuf[T] with O(1) bitmask wrap-around.
- `set`: Hash sets: `StrSet`, of text, which owns copies of its keys, and `HashSet[K]`, of any `K` `==` can compare, held by value.
- `simd`: Hardware 128-bit SSE2 & 256-bit AVX/AVX2 SIMD vector types & operations.
- `sort`: Generic in-place quicksort using first-class function pointer comparators.
- `spsc`: Pure-Strata lock-free single-producer, single-consumer ring queue (`Spsc[T]`).
- `stack`: Deep calls on a stack of their own: `stack.run(size, f, ctx)` calls `f(ctx)` on a fresh stack that may grow to `size` bytes and returns when `f` does, for recursion deeper than the thread's stack allows.
- `str`: String comparison, searching, trimming, splitting, case conversion, and parsing.
- `sync`: Native Windows OS threads, and what they share: a `Mutex`, a condition variable (`Cond`), an `Event` and a `Semaphore`, all on kernel32.dll's slim reader/writer locks and condition variables.
- `sys`: Native Windows system information built directly on Win32 `kernel32.dll`.
- `term`: Native Windows Console & ANSI/VT100 TUI helpers built on kernel32.dll.
- `testing`: What a test may ask for (REFERENCE.md §11): an allocator that checks every block comes back at the size it was given out, a folder of the test's own, output compared with a file of expected output, and fixtures read from the project.
- `testrun`: The runner inside a test program, which the compiler gives every program `strata test` builds.
- `time`: High-resolution Windows performance counter timer.
- `trace`: How a `--debug` program stops: the stack, innermost call first, each frame as the file and line of the statement it was in, then the end of the process.
- `u128`: Pure-Strata 128-bit integers: unsigned `U128 { lo: u64, hi: u64 }` and signed `I128`, two's complement, with the same methods.
- `utf8`: RFC 3629 strict UTF-8 validation, decoding, and encoding.
- `vec`: Generic dynamic array Vec[T], in memory from the allocator it is made with.
- `win32`: Lowest stratum: direct Windows kernel32.dll FFI bindings.
- `windows`: Win64 raw bindings, generated by tools/gen_windows.py from Microsoft windows-sys 0.61.2.
<!-- end: strata doc std -->

Memory is had through `mem.Allocator`: `alloc(size, align)` gives `size` bytes aligned to a power of two, or `null`, with undefined contents; `resize` grows or shrinks a block in place only, saying whether it could; `free` takes the size and alignment the block was allocated with. `std` provides `HeapAllocator` (the process heap, not zeroed), `PageAllocator` (`VirtualAlloc`), `Arena` (growing by chaining blocks from another allocator, or the process heap, freed together), `FixedArena` (over a caller's buffer, never growing), and `LocalAllocator` and `CoTaskAllocator` for memory Windows' `LocalAlloc` and COM families hand over or take back. `std`'s own temporary memory, such as a path converted for a Windows call, comes from each thread's scratch arena through `mem.alloc_temp(n)` and `mem.free_temp(p)`: given back in reverse order it is reused at once, and when the last temporary is given back so are the arena's blocks.

Every `std` collection takes its allocator once, when it is made (`Vec.new[i64](&mem.heap)`, `StrMap.new[V](&arena, 16)`), and makes every allocation and free through it; `mem.heap` is the process heap, shared by every thread. Making one allocates nothing until it holds something; there is no collection without an allocator. Maps and sets copy their keys. A function that allocates a result takes an `Allocator` for it, so the caller chooses where the result lives. A collection that cannot get memory stops the program; `Vec.try_reserve(n)` returns `mem.AllocError` instead, for code that must cope. Growing, shrinking or freeing a collection ends its views; `--debug` builds count those changes and stop the program when two threads use one `Vec` or `StrMap` at once.

An operation on a type a module defines is a method of that type, named without a prefix (`d.push_back(x)`, `t.get(k)`, `Rng.new(seed)`, `U128.from_u64(n)`), and anything else is a free function, also without a prefix (`str.trim(s)`, `fs.read_file(p)`); nothing has a second name. The same operation has the same name and kind of result on every type that has it: `new` and `with_capacity` make a collection from an allocator; `len`, `is_empty` and `capacity` give its size; `get` by index or key, `pop` and `peek` give `?T`, `null` when there is nothing, and so does `remove` by key or handle (a set's `remove` says whether the key was there, a `bool`); taking an item out by its position (`Vec.remove`, `Vec.swap_remove`) gives the item, and a position outside the collection is a bug, which stops the program in every build as a failed `assert` does: `get` is how to ask whether a position holds anything; `insert` adds a key (and value) to a map or set and gives back the value it replaced, `?V`; `contains`, `push`, `clear`, `reserve`, `try_reserve`, `slice` and `free` do what they say; `union_with`, `intersect_with` and `difference_with` change a set in place. The first iterators are a `StrMap`'s `keys()`, `values()` and `entries()`, a `StrSet`'s, `Deque`'s and `RingBuf`'s `iter()`, `str.split(s, delim)` and `str.lines(s)` (views of `s`, a final line break ending the last line), `utf8.code_points(s)` (U+FFFD for a byte that starts no valid sequence), `fs.read_dir(path, alloc)` (each entry's name good until the next step; close the walk with `defer it.close()`), and in the kit `BTree.iter()` (entries in key order) and `Graph.neighbors(u)`. Text sinks share `std.io.Writer`, a structural interface: any type with `fn write_str(self, s: str) -> i64`, such as `fmt.StringBuilder` and `buf.ByteBuf`, is one, and `io.write_i64(w, n)` formats into it.

## Win64 foreign data layouts

`type Bits = union { word: u32, bytes: [4]u8 }` defines an untagged C-layout union. All members begin at offset zero. Size rounds the largest member up to the union alignment. `Bits {}` clears the storage. `Bits { word: 42 }` clears the storage and initializes one member. A union literal accepts at most one member, and union fields cannot declare defaults. Reading another member interprets the same bytes according to its type.

A tagged union (`| A | B(T)`) starts with its tag, the number of the variant it holds counted from 0, in the fewest of 1, 2 and 4 bytes that number every variant: 1 byte for up to 256 variants. Each variant's payload follows, aligned as its fields need, and the union is aligned as its widest part: `| A(u8) | B(u8) | C` takes 2 bytes. An error union `T ! E` is a 1-byte tag, 0 for `ok` and 1 for `err`, then the value or the error at the alignment the larger of `T` and `E` needs: `u8 ! E` takes 2 bytes when `E` is a choice without payloads.

`packed(N) { ... }` and `packed(N) union { ... }` cap each field alignment at N bytes. Supported caps are 1, 2, 4, 8, and 16. Plain `packed` means `packed(1)`. Module-level arrays, records and choices are constants like any other (see "Constants").

A field written `flags: u32:3` is a bit field, as in C: that many bits (1 up to the type's width; a `bool` takes one) of a unit of its integer or `bool` type, placed as Microsoft's C compiler places them, so Windows structures such as `DCB` are described exactly. A bit field shares the unit the field before it is in while their types have the same size and its bits fit, filling it from the lowest bit; otherwise it starts a new unit, aligned as its type is (at most to a `packed` cap); any other field ends the unit. Reading one gives its value (a signed type's sign spread), and writing one, by `=`, a compound assignment or a record literal, changes only its bits. A constant that does not fit is an error; any other value is cut to the width as C cuts it, and stops a `--debug` build. A bit field has no address, `offsetof` gives its unit's offset, and a `--debug` build's `.pdb` describes it to debuggers.

`align(N) { ... }` raises a record's alignment, and so its size, to at least N bytes, as C `alignas(N)` or Windows `DECLSPEC_ALIGN(N)` does. N is 1, 2, 4, 8 or 16: a stack frame is 16-byte aligned, so no local could be placed stricter. It combines with the others: `align(8) packed(2) { ... }`, `align(16) union { ... }`. Locals, globals, array elements and fields of such a record are placed at its alignment.

## Calling foreign code

A *calling convention* says how arguments and results travel between a caller and the function it calls. Every function and every function type has one:

| Written | Convention |
|---|---|
| `fn` | Strata's own. Internal: the compiler may change it between versions, so nothing outside Strata may depend on it. |
| `extern` | The platform's C convention: Windows x64 on Windows. |
| `extern win64` | The Windows x64 convention, on any target. |
| `extern com` | Windows x64, with the rule C++ member functions follow for results: COM and C++ methods. The first parameter is the object (`this`), a pointer. |

The convention appears in three places:

- **Declarations of foreign functions**: `extern "user32.dll" fn MessageBeep(kind: u32) -> i32`, or `extern "x.dll" win64 fn ...`. An `extern "dll" conv { fn a(...) fn b(...) }` block gives one library and convention to many declarations; mark members `up` individually. `extern "obj" fn` names a function in another object file.
- **Function types**: `extern fn(Pt) -> i64`, `extern com fn(*IThing, f64) -> f64`. A foreign function type may be variadic: `extern fn(*u8, ...) -> i32`. A function type's convention is part of the type.
- **Strata function definitions**: `extern fn on_event(p: Pt) -> i64 { ... }` is compiled in the C convention itself, so it can be handed to foreign code as it is, and Strata code can still call it. Such a function cannot be generic, variadic or `main`. `up extern fn` in a DLL is exported as it is.

**Pointers.** C pointers may be null, so a foreign function's pointer parameters and results are `?*T` or `?^T` (and its callbacks `?fn`) unless the binding knows it is required: the Win32 bindings in `std.windows` are generated that way, keeping `*T` only for the object a COM method is called on. C does not say whether a pointer is to one thing or to an array, so a declaration in Strata does, and is believed: the generated bindings have `?^T` where Microsoft's metadata marks an array or a buffer with its size, and for text. Their flags and enums are distinct integer types, constants included, so one kind cannot be passed for another; an enum only ever passed to Windows by value, with values counting on from 0 or 1, is a choice with its integer type written. A `?T` that is not a pointer has no C form and is refused in a foreign signature.

**Values.** A foreign function named as a value (`let f: extern fn(Pt) -> i64 = take_pt`) is its address. A `*u8` (from `GetProcAddress` or a vtable slot) is cast to the function type to call it: `sym as extern fn(Pt) -> i64`. A Strata function *named* where a function type in another convention is expected is converted: the compiler makes a wrapper, once per function and convention, that takes the call in that convention and makes it in the function's own; where both conventions pass the signature alike (all scalars, as for a window procedure), the function is handed over as it is, and saves every register Windows' rules say a function keeps; so does one cast to a pointer or an integer, by its name or out of a variable. A function *value* in a variable keeps its convention, and passing one where another convention is expected, or casting between function types of different conventions, is refused. To go between them on purpose, cast through `*u8`.

**The Windows x64 rules**, as Strata applies them to every foreign call and `extern fn` definition:

| Value | As an argument | As a result |
|---|---|---|
| Integer, pointer, `bool` | in a register by position, or on the stack | RAX |
| `f32`, `f64` | in XMM by position; a variadic argument also in the integer register | XMM0 |
| Record of 1, 2, 4 or 8 bytes | its bytes in an integer register | RAX; for `extern com`, through the hidden pointer |
| Any other record | the address of a copy the caller makes | through a hidden pointer the caller passes first (`extern com`: second, after `this`); the callee hands it back in RAX |

The other side may leave the upper bits of a narrow integer or `bool` undefined; Strata extends it where it reads it. A variadic argument must be a scalar or pointer: widen `f32` to `f64` and 8- or 16-bit integers to `i32`, as C does.

**Errors from foreign code.** A C++ exception or a `longjmp` may unwind through Strata frames to a catcher further out; every frame carries unwind data, so the catcher finds the registers a call preserves as it left them. Strata's `defer` statements in the frames passed over do not run, as in C. A Strata trap inside a callback ends the process, as it does anywhere. Callbacks may run on threads Strata did not start.

**Data.** `extern "python3.dll" var _Py_NoneStruct: PyObject` imports a variable a DLL exports; `var` declarations may stand in an `extern` block beside its functions. `extern "obj" var name: T` names one defined in another object file. Such a name is the foreign variable itself, not a copy: reading, writing, `&name`, fields and elements all reach the memory the other side uses, and it sees every write. Imported data has a type and no initializer, and no calling convention. To call a function pointer it holds, copy it to a local first (`let h = hook` then `h(x)`).

**Unwind data.** Every function Strata compiles is described in the image's unwind tables, in executables and DLLs it links and in objects made with `--obj` (`.xdata` and `.pdata`), so an error raised in foreign code, a debugger or a profiler can walk through Strata frames however the program was put together.

## Constants

A constant is an ordinary expression worked out when compiling, with the meaning it has when the program runs. One is required for a module-level `let` or `var`, an array length, a repeat count (`[0; N]`), a reflection index (`field_name(T, i)`), and a module-level `assert`.

A constant may use numbers, `bool`s, characters, strings and their `.len`, `null`, the `let` constants declared above it or imported, operators, `as`, `if` and `match`, record, array and choice literals, and fields and elements of other constants. A module-level `var` is never read when compiling, since it may change.

**A number with no type of its own** takes the number type that is wanted of it: one written out (`2.0`, `10`), a module-level `let` whose value is one and whose type is not written (`let RATE = 0.5`, `math.PI`), and arithmetic on those. Beside an operator's other side it is of that side's type, whichever side it is on: `2.0 * x` and `x * math.PI` are `f32` where `x` is. Where nothing says, a whole number is an `i64` and a float an `f64`. A whole number is of any integer type that holds it, and is refused for one that does not. A constant with its type written (`let RATE: f64 = 0.5`), a `var`, and a `let` in a function have a type of their own. A generic function's type is taken from its other arguments first: `largest(0.0, x)` is for `x`'s type.

`threadlocal var COUNT: i64 = 0` (also `up threadlocal var`) is a module-level variable each thread has its own copy of, starting from its initializer, through Windows static TLS: `&COUNT` is the copy of the thread that takes it, and ends with that thread. It works in programs, in DLLs (loaded at startup or with `LoadLibrary`), in `--obj` objects, whose thread-locals go in `.tls$` sections, and through `strata link`, which gathers them into one template and supplies `_tls_index` and the TLS directory unless an input (a C runtime) defines them. Only a `var` can be thread-local.

Any Strata function may be called in a constant: `let CRC32_TABLE: [256]u32 = crc32_table()`. It runs when compiling, with locals, loops, recursion, records, arrays, slices and pointers into them, generics and interface calls, and returns a number, record, array, choice or string. What it returns may hold a pointer that is null, or the aligned pointer of an empty slice (`mem.view[i64](null, 0)`), but no address into the memory it ran in, which is gone when the program runs. It may not call foreign code (which includes allocating with `std.mem`), read or write a module-level `var`, or use an atomic or vector intrinsic; and it may not run from inside its own body or `snode` group while that is being checked. A constant may run 100 million steps, 1000 calls deep, in 256 MiB. An error names the chain of calls that led to it: `` `X` -> walk (line 8) -> step (line 2): bounds check failed ``.

`debug_build()` is `true` in a `--debug` build and `false` otherwise, a constant of the build: code under `if debug_build() { .. }` costs nothing in other builds. A constant using it has the value it has in the build being made.

A `--debug` program checks as it runs, and stops with a message naming the file and line when a check fails: an integer result that does not fit its type, a division by zero, a shift outside the width, an index out of bounds, a view used after its collection changed, a collection used from two threads at once; an integer made a `*T` (or `?*T`) with `as` that is not a multiple of `T`'s alignment; and a `match` on a choice whose tag is none of its variants (memory read as a choice it does not hold). `mem.heap` keeps a header before each block: a block freed twice, freed or resized at another size, or not given out by the heap stops the program; a fresh block is filled with `0xCD` and a freed one with `0xDD`, so memory never written, or written after a free, reads the same every run; and a freed block waits among the last 64 freed before it goes back to Windows, when a write after the free is found. Every stop of a `--debug` program, these checks, `panic`, `unreachable` and a failed `assert`, then writes the stack, innermost first, as the file and line of each frame's statement (`std.trace`); code the compiler inlined shows as its own line and then the line of the call it was inlined at, and a call made last in a function, which the compiler turns into a jump, leaves no frame of the caller's to show.

The checks a `--debug` build makes are always on: an integer result that does not fit its type, a division by zero, a shift outside the width and an index out of bounds are compile errors (`+%`, `-%` and `*%` wrap, as at run time). An `f32` is rounded to single precision at every step.

A module-level `assert(cond)` is checked when compiling, in source order, and a false one is an error: `assert(sizeof(Header) == 16)`.

## Pointers: one thing, or a row

**A pointer is to one thing, unless it says it is into a row.**

| | One thing | A row |
| --- | --- | --- |
| Its type | `*T` | `^T` |
| Made by | `&x` | `^a[i]` |
| Used by | `p.name`, `p.x`, `p[i]`, `p.len`, `p.*` | `p[i]`, `p[a..b]` |

**A dot and brackets on a `*T` act on the `T`:** a record's field, and of an array or a slice its letters, `.len`, items and slices. With `p: *[3]f32`, `p[1]` is the array's second number and `p.x` its first; a `--debug` build checks the index as it does the array's. `p.*` is the whole `T`, to copy or to replace. Nothing is written two ways: `p.*.x` and `p.*[1]` are refused where `p.x` and `p[1]` do the same. They go through one pointer, so a field through a `**T` is `p.*.name`. Brackets on a pointer to something with nothing in it to count, a number or a record, are refused: a `*T` does not step.

**`^a[i]` is the row that starts at item `i`** of an array, a slice or another row, so `^p[n]` is `n` items further along. `i` may be the length: the end is a place in the row with no item at it, and an empty slice has one. Brackets on a `^T` count along the row: with `p: ^[3]f32`, `p[1]` is the second array and `p[1][0]` its first number. A row does not know where it ends, so no index into it is checked and a slice of it says its end. Where the length is known, a slice is the better thing to pass; a slice's `.ptr` is a `^T`.

**Neither becomes the other by itself.** `&p[i]` is one item of a row, and `^p[0]` the items of the array a `*[N]T` points to. `as` changes between any two: `&header as ^u8` is a record's bytes, and `&x as ^f32` a row of one. A generic function's `*T` takes a pointer to one thing and its `^T` a row.

Only the checker tells them apart. Both are an address, and a program is the same code whichever it says.

## Arithmetic on arrays

A fixed array of numbers is a vector: `[3]f32` a place, `[4]u8` a colour. There is no other type for one.

**The operators work element by element**: `+`, `-`, `*`, `/` and unary `-`, and for whole numbers `%`, `+%`, `-%`, `*%`, `&`, `|`, `^`, `~`, `<<` and `>>`, each also with `=` after it, on two arrays of one length and number type, each element with the one in its place: `[1.0, 2.0] * [3.0, 4.0]` is `[3.0, 8.0]`. A number on either side stands for an array of it: `p + v * dt`, `2.0 * v`. Each element is what the operator gives for two numbers, with the stops of a `--debug` build. An operator never puts elements in different places together, and arrays of different lengths or number types do not mix. `==` and `!=` compare whole arrays and give one `bool`; `<`, `<=`, `>` and `>=` are not for arrays, and no operator but those two is for an array of arrays. A slice has none.

Everything in the expression that is not arithmetic on arrays is worked out once, first, left to right; then the elements. No array is made in between. What is assigned to may be among what is read: `v.yx = v.xy` and `v /= v[0]` do what they say.

**A function of `std.math` takes an array as it takes a number**, an element at a time, where its arguments are all of one number type and its result is that type or a `bool`: `math.sin(v)`, `math.max_f64(v, 0.0)`, `math.is_nan(v)`, which gives a `[N]bool`. A number stands for an array of it here too. One that gives two results or takes another type beside is called for one element at a time, and so is a program's own function: that a call goes over an array is said by a loop.

**Letters name the elements** of an array of two, three or four numbers: `x`, `y`, `z`, `w`, or for a colour `r`, `g`, `b`, `a`, the two not mixed. One letter is the element (`v.x` is `v[0]`); several are a new array in that order (`v.zyx`, `v.xy`, `v.xxx`). One of several letters is assigned to where none is twice in it: `v.xy = [1.0, 2.0]`, `v.rgb *= 0.5`. A letter past the array's end is refused.

**A vector with a name of its own** is a distinct array, `type Vec3 = distinct [3]f32`: it has its base's operators, letters, indexes and literals, and the methods declared for it.

It is not operator overloading: a program cannot say what `+` means.

## The order an expression is worked out in

**An expression's parts are worked out left to right, as they are written, each once:**

- the two sides of an operator, the left first (`&&` and `||` stop at the part that settles them);
- what is called, then a method's receiver, then the arguments, each finished before the next begins;
- the values of a record, an array or a tuple, in the order they are written and not the order the fields are declared;
- what is stored into (its indexes and pointers) before the value stored, for `=` and for `+=` and its kin;
- the two ends of a range or a slice, the start first; a loop's once, before its first turn.

**A value is read when its turn comes.** A later part that changes a variable does not change what an earlier part read: with `x` at 1, `x + bump(&x)` adds 1, and a record passed before an argument that clears it arrives as it was. `x += e`, with any operator, is `x = x + e` with the place of `x` found once: the `x` added to is the one from before `e`, so `x += bump(&x)` adds to 1 too.

It is the same in an optimized build, in a `--debug` one and when worked out while compiling. Where no part can tell, the compiler may do the work in any order.

## Floating point

`f64` and `f32` are IEEE 754's binary64 and binary32. `+`, `-`, `*`, `/`, `math.sqrt` and `math.sqrt_f32`, and the conversions written with `as` to a float, give the exact result rounded to the nearest (ties to even), as IEEE 754 requires; an `f32` is rounded to single precision at every step.

**A float made a whole number with `as`** goes toward zero and stops at the type's limits: `-2.9 as i32` is -2, `300.7 as u8` is 255, `-1.5 as u64` is 0, `1e30 as i64` is the largest `i64`. A NaN gives 0. Every build gives the same, and so does working it out while compiling.

**Every floating-point operation and every function in `std.math` gives the same bits on every machine Strata runs on, in an optimized build and in a `--debug` one, and when worked out while compiling.** A NaN is included: of two NaN operands, the first operand's comes out, whichever way round they are written. So a replay, a game kept in lockstep across machines, a table computed when compiling and a test's expected output hold everywhere. What keeps it:

- No function chooses its code by the processor for a floating-point result.
- The compiler never fuses `a * b + c` into one operation, never reorders or regroups floating-point arithmetic, and never vectorises it.
- No approximate instruction (`rcpss`, `rsqrtss` and their kin, whose results differ between Intel's and AMD's processors), no x87 instruction, and no call to the C runtime or the system is used for a floating-point result.
- The compile-time interpreter carries out the same operations in the same order.
- A new target keeps the same rules.

`std.math`'s tests hold, for each function, a digest of its results on a fixed sequence of inputs, worked out when compiling and when running, in both kinds of build, and compared with a value written in the test; a backend test checks that no fused, approximate or x87 instruction is emitted. A function's results may change from one version of Strata to the next, to make it more accurate or faster. What holds in every version is that it stays true to itself: the same bits on every machine and in every kind of build, and within the accuracy its documentation gives. Each such change is named in the roadmap's Progress Log, so a program that keeps results from one version to compare with another (a recorded replay, a saved simulation) knows which functions moved. How close each function is to the exact result is given in its documentation.

## The stack

Each thread of a program has a stack of **2 MiB**: the main thread, and every thread `std.sync.spawn` starts. `sync.spawn(entry, arg)` takes its context typed, as `std.stack.run` does: `entry` is a `fn(*T) -> u32` and `arg` a `*T`, so a context of the wrong type is a compile error; a `fn(*u8) -> u32` with a `*u8` is `spawn[u8]`. Windows only reserves that much address space; memory backs a page of it when the stack first grows into it, so a larger size costs nothing until a thread uses it. A program that needs more sets it with `stack = "8MiB"` under `[package]`, or `--stack 8MiB` for one file. A size is written in KiB, MiB or GiB (powers of 1024) or in bytes, in whole steps of 64 KiB from 64 KiB to 1 GiB. `sync.spawn_with_stack(entry, arg, bytes)` starts one thread with a stack of its own size.

A library or an object file runs on the threads of the program that uses it, so it cannot set a stack; it is checked against the 1 MiB Windows linkers give unless told otherwise.

The compiler never puts anything large on the stack that the program did not write there. A function whose frame is larger than the stack it will run on is a compile error, since every call to it would end the program; the error names the largest values in the frame. Large data belongs in memory the program allocates itself, `mem.alloc_pages(n)` with `defer mem.free_pages(p)` or an `Arena`, reached through a slice or a pointer. A frame of a quarter of the stack or more is a warning.

Where calls do not recurse, the compiler adds up the frames along each chain of calls, from `main` and from every function nothing calls directly (thread entries, callbacks, tests), and warns where the deepest chain needs more stack than the program's threads have, naming the chain as compiled (a function inlined into its caller is part of the caller's frame); a call through a pointer or into another library adds nothing, and a chain through a function that recurses or through an `snode` is not counted. How deep calls go is decided while the program runs, so no compiler can rule out running out of stack through recursion. A program that does so writes what happened, and on which thread, to standard error, and still ends with `STATUS_STACK_OVERFLOW` (0xC00000FD); it never carries on. Recursion over input of unknown depth should cap its depth, as `kit.data.json` does, or recurse into the smaller part and loop over the rest, as `std.sort` does. A call that needs to go deeper than the thread's stack allows can run on a stack of its own: `stack.run(size, f, ctx)` calls `f(ctx)` on a fresh stack that may grow to `size` bytes, through a Windows fiber on the same thread, run to completion before `run` returns; thread-local variables are the thread's own, `run` may be called inside another `run`, and running out of its stack ends the program in the same way.

## Tooling CLI

`build`, `run`, `test` and `check` take `-` for their file: the source is read from standard input and stands as `stdin.str` in the current folder, where an import with no prefix is then looked for, so a generated program is built without being written to disk (`build -` needs `-o`). The library does the same with `strata::compile_source`, `compile_tests_source` and `check_source`, which take the text and the name it stands under.

- `strata new <name> [--kit]` — Scaffold a program, or with `--kit` a kit, with its `strata.toml`
- `strata build [file.str] [-o out] [--gui | --dll | --obj] [--debug] [--stack size] [-p member]` — Build the project here, or one file; `--stack` sets one file's stack (see *The stack*). With `--debug`, a program or DLL also gets a `.pdb` beside it, named in its debug directory: its functions, each statement's line, and each function's locals and parameters with their types, which Visual Studio, WinDbg and `dbghelp` read. A `--debug` build keeps named locals in memory, where a debugger can read them, and so runs slower than a release build. A project builds to `build\release` or `build\debug` and is skipped when nothing it was made from has changed
- `strata kit install [folder] | pack [folder] [-o out] | list` — Install a kit into your store, pack one with everything it needs, or list what is installed
- `strata where` — Show where the toolchain, the kit store and the current project are
- `strata link <a.obj> <b.obj>... [-o out.exe]` — Multi-object AMD64 COFF linker
- `strata run [file.str] [--debug] [--stack size] [-p member] [-- args...]` — Build and run the project here, or one file; arguments after `--` go to the program
- `strata test [file.str] [name] [--debug | --both] [--list] [--json] [--update] [--no-cache] [--timeout seconds] [--mutant n] [--stack size] [-p member]` — Run the `test "..."` blocks of every source file in the project here, or of one file. A failure is one test's: the test program (`std.testrun`) announces each test as it starts and passes, so when it stops, with a failed `assert`, a crash or a test running past its time limit (`--timeout`, 120 seconds unless given), the test running then has failed and the program starts again at the next; a test running past 10 seconds is reported on standard error while it runs. A test that reaches a module-level `var` of the program, directly or through calls, runs in a process of its own. A project's files build and run in parallel and report in their order; each test's output is shown with it, the failures are listed again at the end, and the run ends `N passed, M failed.` with status 1, or `N test(s) passed.` Results are printed as each test ends. `name` runs only the tests whose name contains it (a lone argument is a file when it ends in `.str`, is `-`, a folder or a manifest, and a name otherwise), and the tests it leaves out are counted (`, K filtered out`). The build is release unless `--debug` is given; `--both` runs release and then `--debug`, naming the build beside each test. `--list` lists the tests instead of running them, with their files in a project; `--json` writes one line of JSON a test, `{"name", "file", "mode", "result", "cached", "time_ms", "output", "failure", "fixtures"}`, with `"reached"`, the points of the code the test reached, when the program records them (`std.testrun.reached`), and one for a file that did not build, and nothing else on standard output. `--update` has `testing.expect_output` write the output it is given as the expected output instead of comparing. A file's test program is kept, one for each file and build, and built again only when the compiler, the build or a source file it is made from has changed (source from standard input counts as one); a test that passed is not run again while its program and the fixtures it read are unchanged, and is reported `ok (cached)` before the tests that run, and counted (`(N cached)`). Only passes are kept. `--no-cache` builds and runs everything, and `--update` runs everything. `--mutant n` tells the test programs which mutant they are (`std.testrun.mutant`, 0 for the program as written), for a tool that builds mutants into one program through a pass over the IR; passes are kept for each mutant apart.
- `strata bench <file.str> [--runs N]` — Micro-benchmark compile time, `.text`/`.exe` size, and native runtime
- `strata check [file.str] [--json] [-p member]` — Typecheck & bottom-up visibility verification of the project here, or of one file (with LSP JSON diagnostics)
- `strata symbols <file.str>` — JSON symbol outline for editor/LSP integration
- `strata doc <file.str> [--all] [-o out.md]` — Markdown API documentation generator; `strata doc <folder> [-o out.md | --into file.md]` lists the folder's modules with the first sentence of each one's `//!` documentation, `--into` putting the list between the file's `<!-- begin: strata doc NAME -->` and `<!-- end: strata doc NAME -->` lines
- `strata fmt <file.str> [--write]` — Canonical source formatter
- `strata rails [level] [--check...] [file.str] [options]` — Starts `strata-rails.exe`, rails, from beside the compiler with the same arguments, and ends as it ends; without it, says how to get it. Rails is a program of its own, built on the compiler's library from the same workspace and released with `strata.exe`; it refuses a compiler from another build, since it must run exactly the IR and check exactly the `std` its compiler makes. Its levels and checks are under *Rails* below, and in detail in REFERENCE.md §12
- `strata version [--build]` — The compiler's version; with `--build`, the build it is: a hash of its version and source, the same in every program built on the compiler's library from that source (`strata::BUILD`)
- `strata ir | disasm | dump <file.str>` — Inspect Strata IR, x86_64 disassembly, or PE32+ headers. With `--lines`, the IR and the disassembly of an optimized build show where each statement starts (and, for code written in line, the line that called for it), the program being byte for byte what it is without. With `--debug`, the IR and the disassembly show where each statement starts (`; file.str:line:col`), the positions a `--debug` build carries through optimization to its machine code

### Rails

Rails (`strata-rails.exe`, started by `strata rails`) checks what the compiler cannot: memory and
threads as the program runs, the real program on a guarded heap, the code read for what certainly
goes wrong, what a release needs, and whether the tests would notice a mistake. It reports; it
does not pass or fail, and its exit code says only whether it could run (0 it ran, 1 it could not,
2 a command line it cannot read).

It runs at a level, each running everything the one before it does: `light` (`static`; the tests
in `--debug`; no compiler warnings; every file as `strata fmt` writes it), `moderate` (`native`;
the tests in release; the build made twice and compared), `heavy` (`memory`, `threads` with a few
thread orders, and `audit`) and `full` (`threads` in every order of a small test and many orders of
the rest; `mutate`). A level runs its checks over the tests of a file that has them. `memory` and
`threads` run on the compiled engine, their checks compiled into the program, unless `--exact`,
`full`, `--seed` or `--exhaustive` asks for the exact engine, an interpreter that also checks the
stack and leaks and tries threads in orders of its own choosing. Each check is
also a flag: alone, flags run only those checks; with a level, they add to it. With neither, rails
runs nothing and lists the choices. Given no file, rails checks the project in the current folder,
each of its files with tests. A project's `[rails]` section moves a check to another level and sets
the thread orders (see REFERENCE.md §12).

### Projects, workspaces and kits

Commands take their options in any position, print status lines on the error stream (`--quiet` hides them), and exit with 0 for success, 1 when the work failed and 2 when the command was not understood. `run` and `test` pass on the status of the program they ran.

A **project** is a folder with a `strata.toml`. `build`, `run`, `test` and `check` given no file use the project the current directory is in; they also take a project's folder or its `strata.toml`. One file given by name is built on its own, and if it is inside a project it sees what that project sees.

```toml
[package]
name = "editor"
version = "0.3.1a"        # any text
kind = "gui"              # exe (the default), gui, dll, kit or megakit
entry = "src/main.str"    # the default; a kit has none
stack = "8MiB"            # a program's stack; 2MiB when not given
license = "MIT OR Apache-2.0"   # an SPDX expression, which rails' audit reads

[dependencies]
json = "1.4.0"            # an installed kit, by exact version

[dev-dependencies]
engine = "../engine"      # a kit used from its folder, while neither is released

[rails]
licenses = "MIT OR Apache-2.0 OR BSD-3-Clause"   # the licences accepted in the kits used
```

A manifest is a small part of TOML: sections, text, and lists of text. An unknown section or setting is an error naming its line. A path in a manifest stays inside the manifest's folder.

A **kit** is a package other code imports: every module under its `src` folder, as `kit.<name>.<module>`. A kit comes from one of three places, and its name from only one of them:

- **Shipped** with the toolchain (the `kit` folder beside `std`). Always available, never declared.
- **A member of the same workspace.** Used by the other members as it is on disk, with nothing to install.
- **Installed** in the user's store, `%LOCALAPPDATA%\Strata\kitstore\<name>\<version>` (or the folder named by `STRATA_KITSTORE`). Named in `[dependencies]` with its exact version.
- **A dev dependency**, named in `[dev-dependencies]` by the folder it is in, relative to the manifest and allowed outside it: a game and its engine kept as projects of their own, each used by the other's commands from disk, changes included, with nothing installed. Its own dependencies come along, and its own dev dependencies are relative to its manifest. A package with dev dependencies is neither installed nor packed, a folder on one machine being no release, until each becomes a version in `[dependencies]`.

`std.*` and `kit.*` mean library code and nothing else: they never resolve to a file of the project's own, and the current directory is never searched. The toolchain's folder is found from the compiler program's own location, or named by `STRATA_HOME`.

A version is text, compared for equality and never interpreted. A program has one version of a kit: two kits that need different versions of a third stop the build, and both are named.

A **workspace** is a manifest with `[workspace] members = ["app", "kits/shapes"]`. Run in its folder, a command applies to every member, and `-p` picks one. All members build into one `build` folder there.

A **megakit** is a workspace of kits released as one, so that a version names one combination of them that was tested together: its manifest's `[package]` has `kind = "megakit"`, the release's name and version, and the `[dependencies]` every member uses, and its `[workspace]` lists the members. A kit member's modules are `kit.<megakit>.<member>.<module>` (`kit.strata3d.render.mesh`), in the workspace, between members and anywhere else, and by no shorter name; its manifest gives only its name and `kind = "kit"`, its version and outside kits being the megakit's. A megakit has no modules of its own. Its program members are worked on beside its kits and are not released. A member is released only with its megakit, never packed alone. `strata new <name> --megakit` makes one with a member `core`.

`strata kit pack` in a megakit's folder works out, from each kit member's imports, the members and the outside kits it uses, checks each member with only those, and packs the megakit whole with them recorded (`[member-siblings]`, `[member-kits]`), its kit members, and its outside kits in `deps`; it is installed whole, as `<megakit>\<version>` in the store. A program takes it whole, `demo = "1.0"`, or by members, `"demo.render" = "1.0"`, which brings that member, the members it imports and only the outside kits they use. Either way it is one installed version: taking two versions of one megakit, by any members, is the error of two versions of one kit. `strata kit list` shows each megakit's members, with what each brings.

`strata kit pack` writes a package with every installed kit it needs in a `deps` folder laid out like the store. `strata kit install` copies into the store whatever it does not hold yet. An installed version is never replaced, and an install that would leave a kit without something it needs copies nothing. Neither command, nor a build, ever runs a project's code.

A project's output is **up to date** when the build request, the compiler, the contents of every source file read, and every place an import was looked for and not found are all as they were. Files are compared by content, not by time.
