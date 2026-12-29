# Strata Language Specification (v1.0)

**Strata** is a compact, modern systems programming language targeting native Windows x86_64.
It owns its entire compiler stack — lexer, parser, semantic analyzer, monomorphizer, IR optimizer, x86_64 GPR/XMM register allocator & machine-code generator, Intel-syntax disassembler, AMD64 COFF `.obj` emitter & multi-object linker, and Windows PE32+ EXE/DLL linker with full 64-bit ASLR — hosted in Rust with **zero external dependencies**.

## Design Pillars

1. **One Feature Per Concept** — No C++ sprawl, no duplicate mechanisms:
   - **Bindings**: `let` (immutable) and `var` (mutable), including tuple destructuring `let (a, _, c) = expr`. `let` holds for the name and not for what is reached from it: see *What may be done through a view*.
   - **Functions & UFCS**: Single `fn` construct for free functions, method-style UFCS (`a.add(b)` -> `add(a, b)` or `add(&a, b)`), first-class function pointers (`fn(i64, i64) -> i64`), and zero-cost inline anonymous `fn(...) -> ... { ... }` literals. Every function is a value: a free function by its name (`apply(double, 3)`), a method by its path (`Point.len`, `geo.Point.len`), a generic one given its type arguments (`double[i64]`, `map_body[T, U]`, `first[*u8]`) or told them by the function type it is expected to have (`let f: fn(i64) -> i64 = double`). Brackets after a name are type arguments when there is more than one or one is a type that could not be an index; a single name or value in them is an index, unless what it follows is a generic function. No classes, no `impl` blocks.
   - **Types**: One `type` keyword for structs (`{ ... }` with optional default field values), byte-packed structs (`packed { ... }`), tagged unions (`| A | B(T)`; a choice whose variants carry nothing may give them values and the integer type they are held in, `type Kind: u32 = | A = 1 | B = 7 | C`, unwritten values counting on from the one before and the first from 0, the tag otherwise as small as holds them; `Kind.B as u32` is 7, a number becomes a variant only through `Kind.from(n) -> ?Kind`, never a cast, and a choice crosses into foreign code, in a signature or a record one reaches, only with its integer type written; such a choice is also a list of its variants: `loop e in Easing { }` walks them in the order declared, and `Easing.parse(s) -> ?Easing` gives the variant of a text, so menus, help text and configuration follow the type when a variant is added; every choice has `Easing.count`, how many variants there are, `e.name()`, a variant's name as declared, and `e.text()`, how it is written outside the program: the text given it where it is declared, `| Debug = "debug"` or with its number `| Busy = (16, "busy")`, or else its name; generic code reaches all of these through a type parameter, `T.count`, `loop v in T { }`; a variant or method of the same name the choice declares itself comes first), aliases, and distinct types (`type Meters = distinct f64`: the base type's representation and operators, so `Meters + Meters` is `Meters`, but not interchangeable with the base or another distinct type; a literal takes the type it is given, one made from an array is indexed and written as an array is, methods may be declared on it, `as` converts to and from anything with the same base, and one whose base is an integer indexes arrays); plus lightweight tuples `(A, B)` with `.0`/`.1` indexing.
   - **Control Flow**: One `loop` keyword (`loop {}`, `loop cond {}`, `loop i in a..b {}`, `loop i in a..=b {}`, `loop x in slice {}`, `loop i, x in slice {}`, `loop &x in slice {}`; a plain `x` is a copy of the item in what it means, `&x` its address, so that an item is changed without counting; `a..=b` is `a..b + 1` from the start, the one shape of a counted loop the optimizer knows; a range written backwards is refused, for it holds no number and reads as counting down; an array is looped over through a slice of it, `loop x in arr[..] {}`, which reads it in place; `loop x in it {}` over an iterator, a value whose type has `fn next(self) -> ?T` (`std.iter.Iterator[T]` as an interface), which is the loop `loop { let x = it.next()  if x == null { break }  body }`: a variable after `in`, or a field, an item or what a pointer points to, is advanced where it is, which is found once, before the loop, so a later loop goes on where an earlier one stopped, one whose `next` can fail (`?T ! E`) is walked with `loop try x in it {}`, which hands the failure on as `try` does, a call or other temporary is held by the loop, `loop i, x in it` counts the steps, and anything that is not a slice, a range or an iterator is refused), expression-capable `if`/`else`, and exhaustive `match` expressions, whose patterns are written as the values they match are (see "Patterns"); a choice whose variants carry values compares with `==` and `!=` against one that carries none (`s == Shape.Empty`), testing for one variant without a `match`.
   - **Cleanup**: `defer` executes deterministically in LIFO order on every scope exit (`return`, `break`, `continue`, `try` error propagation, or fallthrough). `errdefer` runs only when the function returns an error (`return err(e)`, `try`, or returning an error union that holds one), in the same LIFO order as the `defer`s around it, to undo the earlier steps of a function whose later step failed; a scope left any other way drops its `errdefer`s. It is allowed only in a function that returns an error union, and not inside a `defer`. The names in a deferred statement are those it had where it stands: a variable declared later, beside it or in a scope that is left, does not take the place of one of the same name.
   - **Errors**: Value-based error unions `T ! E` with `ok(v)`, `err(e)`, `try expr`, and `expr catch |e| { ... }` (`expr catch null` where a `?T` is wanted). A failure is used, passed on or ignored in so many words, `_ = expr`: one that is held and never looked at, in a name, a tuple or a record, is refused. An action that can fail but has nothing to hand back returns `void ! E`, and succeeds with `ok()`. A bug is not an error to handle: `assert(cond)`, `panic(message)` and `unreachable()` stop the program, writing the file and the line (and `panic`'s `str` message, with the calls that led there) to the standard error and ending with exit code 1, in every build. `panic` and `unreachable` are statements that never finish, so like `return` they may end a function that returns a value, a `catch` handler or a branch; `unreachable()` marks a path that never runs, such as the end of a function whose every case returns. When compiling, a constant that reaches either is an error naming the chain of calls.
   - **Optional values**: a value that may be missing is `?T`, for any `T`; a failure with a reason stays `T ! E`, and the two combine (`?T ! E`: a lookup that can also fail). A `T` is accepted where a `?T` is expected (and the address of what has an interface's functions where a `?Shape` is), `null` is the empty value of every `?T` and of nothing else, and `x == null` / `x != null` ask which. A `?T` is used as its `T` only once a check has settled it: after `if x == null { return }` (or `break`, `continue`, `panic`, `unreachable()`, anything that leaves), inside `if x != null { ... }`, across `&&` and `||` as the condition reads, in the body of `loop x != null { ... }`, after `assert(x != null)`, and after an `if` whose every branch leaves `x` checked. This *narrowing* applies to locals, parameters and module-level `let`s; a field or a `var` global is copied to a local first, an assignment ends it until the next check, and so does taking the variable's address. A `defer` keeps what was checked before it, but for what the rest of its block assigns or takes the address of; what the `defer` itself writes is unchecked once its block is left. `match` takes a `?T` apart: `match x { null => a, v => b }`. Two `?T`s, or a `?T` and a `T`, are not compared with `==` (compare with `null`, then the value), except pointers, where a `*T` and a `?*T` compare as addresses. `??T` keeps its levels apart, and a check narrows one level. A `catch` where a `?*T` or `?fn` is expected may yield `null`. `*T` always points at something and function types are always callable; `?*T` and `?fn` are the ones that may be null, so dereferencing, indexing or calling one, or casting it to a `*U`, needs a check first. `?*T` and `?fn` are held as the bare pointer, null being 0; any other `?T` is the value followed by a one-byte flag, padded to the value's alignment (`?i64` takes 16 bytes). An empty slice made from nothing (`mem.view(p, n)` with `p` null) points at its type's alignment, never at an allocation: freeing it does nothing. `[]` is such a slice where a `[]T` is wanted, and an error anywhere else, since nothing there says what it is a slice of.
   - **Escape check**: no pointer, view or collection leaves the function that owns what it points into. A value is followed through `let`s, assignments, records (field by field for a local, and for one taken apart by a pattern), arrays, interface values and calls, using a summary of each function saying which of its parameters its result may point into, and which its error, worked out for the whole program. What points into a local's storage (`&x`, `&x.f`, an array's `x[a..b]`) or into a value with no name (`&P { x: 1 }`, `[a, b][..]`), which is a local of its block, or into memory a local owns (what a local arena hands out, a view of a local collection's buffer taken through its address, such as `v.slice()`), may not be returned, stored in a global, or stored through a parameter where the caller can reach it. Returning the local itself is allowed: a collection taken out of a function takes its memory along, an arena that is a field of a record takes along what the other fields point to in it (unless a `defer` names it), and so does a pointer read straight out of one of its fields. An address kept as an integer is not followed when it is stored. Not followed either: stores a called function makes through its parameters, memory reached through a new allocation, and calls through function values.
   - **Generics**: Monomorphized `[T]` parameters on `fn` and `type` (structs & tagged unions) with automatic call-site type inference; a generic function given its type arguments, or told them by the function type it meets, is a function value like any other. A call's arguments say its types first, then the place its result goes to (`return vec.Vec.new(a)`, a field, a parameter, a `let` with a type), and last a number that has no type of its own; a record literal is told by its place the same way (`return Box { v: 4 }`). Nothing is taken from a later line: `let v = vec.Vec.new(a)` is an error, and `vec.Vec.new[i64](a)` says it. A parameter whose bound is an integer type or `bool` takes a value instead of a type (`type Ring[T, N: i64] = { items: [N]T }`, `fn sum[N: i64](a: [N]i64)`): written as a number, `true`/`false` or the name of a constant (`Ring[i64, 64]`, `Ring[u8, SIZE]`), read from an argument's array length when not written, usable as a value and an array length in the body, and part of the instance, so `Ring[i64, 64]` and `Ring[i64, 128]` are different types.
   - **Built-in Testing**: First-class `test "name" { ... }` blocks and `assert(cond)` executed via `strata test`. A test declared `test "name" expects panic("text") { ... }` passes only if the program stops while it runs, with what it printed containing `text` (a failed `assert`, a `panic`, a check of a `--debug` build); running to its end or stopping with other words fails it. It runs in a process of its own, and the stop it was declared to make is not printed when it passes; a test program run on its own, outside `strata test`, skips it. An error that a `try` in a test meets fails the test, with the line, what was tried and the error; the test returns, running its `defer`s; it is no stop that a test may expect. `bench "name" { ... }` beside the tests holds one loop over `testing.rounds()`, at its own level, which `strata bench` times and `strata test` works once: in each round what it reads from outside is taken as perhaps changed and what its own statements work out as used, so that nothing timed is left out, and `testing.keep(&x)` says the same of a value deeper in; no `break`, `continue` or `return` leaves a round. `testing.skip(why)` ends a test where it stands, neither passed nor failed, and leaves as `panic` does; no skip is kept as a pass. `test` before another item (`test use std.testing`, `test fn helper()`, `test type`, `test let`, `test var`, `test extern`) makes it part of the file's tests: a build that is not the file's own test build drops its tests and these items, so a program that imports the module never loads what its tests use. In the file's own test build they are a module of their own, after every other, which sees all of the file's items, private ones too, and its imports, and so may import a module that imports the file (the tests of `std/fs.str` use `std.testing`, which uses `std.fs`). A `test` item cannot be `up`, and is not part of an `snode`. `std.testing` gives what a test may ask for: `&testing.alloc`, an allocator that stops a free or resize at a size other than the block's and fails a test that leaves blocks behind (with their count and bytes), and may be given blocks and take them back on any thread; `testing.temp_dir()`, a folder of the test's own, removed when it passes and kept and named when it fails; `testing.near(a, b, within)`, whether two floats are that close, a NaN being near nothing; `testing.check(property, runs)`, a property tried on made-up inputs, the test failing with the smallest it is false for and the seed; and `testing.fixture(path)`, a file read from the project's root and reported as the test's (in `--json`'s `fixtures`). A test runs in its project's root folder. A failed `assert` writes `file:line: assert(cond) failed` to standard error, as the condition is written, then the value of each operand of a comparison in it, lined up under their names, and stops the program. A literal is not repeated. A program that `strata test` builds shows values of any type but a pointer as `{}` prints them, the arguments of a call that gives the `bool`, long texts and arrays from where the two first differ, and the variables of the loops around the `assert`; any other shows numbers, `bool`, `str`, a choice whose variants carry nothing (by its variant's name) and a `?T` of one. Each operand is worked out once, before the comparison, and `&&` and `||` still stop where they would; `a && b` shows its first false part, and `a || b` every part, since each was worked out, at any depth (`(x > 1 && y > 2) || z == 3`). `assert(cond, "format {}", args...)` adds a message in `std.fmt`'s form after the values (the module must `use std.fmt`). An assert in a module of `std`, or in code run while compiling, says only the first line.
2. **Bottom-Up Visibility Direction**:
   - **Architectural (Module DAG)**: Every declaration is module-local by default. `up` lifts an item strictly **one stratum upward** to direct importers (`use mod`). Items never leak transitively; intermediate layers must explicitly re-lift (`up use mod`). Cyclic module graphs are rejected.
   - **DLL Exports**: When building a Windows `.dll` (`strata build --dll`), `up fn` items in the top stratum are automatically exported in the PE32+ Export Directory Table.
   - **Lexical (Define-Before-Use)**: Each module is checked in declaration order. A function can call itself; one that does so on every way through it never ends, and is an error, as is one that finds itself by the dot (`fn area[T](a: *T) -> f64 { return a.area() }` for a type with no `area`). A named `snode` groups function definitions at one position. Members can call one another in any order, including through generic functions. An snode may contain independent functions, helpers, or several cycles. Each member has its ordinary module-level name and its own `up` visibility. The group name labels the declaration for readers and tooling.
3. **Native Windows Systems Programming & Hardware Intrinsics**:
   - Direct Win64 FFI via `extern "kernel32.dll" fn ...`, `extern "ws2_32.dll" fn ...`, `extern "user32.dll" fn ...`, and `extern "obj" fn ...` (cross-COFF object linking), with calling conventions on functions and function types (`extern fn`, `extern win64`, `extern com`): see *Calling foreign code*, *A program's own DLLs* and *Object files*.
   - Raw pointers, never null: `*T` to one thing and `^T` into a row of them (*Pointers: one thing, or a row*, below; `?*T` and `?^T` are the ones that may be null: see *Optional values*), fat-pointer slices `[]T`, `str` (one text, laid out as a `[]u8`: see *Text, and a run taken as one value*), fixed arrays `[N]T` (including named const lengths), `sizeof(T)`, `alignof(T)`, `offsetof(S, field)`, explicit `as` casts (a float cast to an integer type truncates toward zero, stops at the type's limits, and turns NaN into zero; a fixed array of numbers is cast to one of the same length, `v as [3]f64`, each element as the number would be). An integer literal must fit the type it is given, in any base and with its sign; one written to set particular bits of a signed type is cast, as in `0x80000000 as i32`. Integer `+`, `-` and `*` are not meant to overflow: where the compiler can work the answer out and it does not fit, that is a compile error, and a `--debug` build stops the program at any other overflow and names the file and line. Arithmetic that is meant to wrap round is written `+%`, `-%`, `*%` (and `+%=`, `-%=`, `*%=`), which are never checked, and bitwise compound assignments (`&=`, `|=`, `^=`, `<<=`, `>>=`).
   - Atomic operations: `std.atomic` gives `load`, `store`, `exchange`, `compare_exchange`, `fetch_add`, `fetch_sub`, `fetch_and`, `fetch_or` and `fetch_xor` on integers of 1, 2, 4 or 8 bytes, pointers (`*T`, and `?*T` or `?fn`, held as the pointer) and `bool` (the `fetch_` ones on integers), `fence` and `spin_hint` (`pause`), each naming an `atomic.Order` known when compiling (`Relaxed`, `Acquire`, `Release`, `AcqRel`, `SeqCst`). The compiler makes each one instruction (`mov`, `xchg`, `lock xadd`, `lock cmpxchg`, or a `lock cmpxchg` loop for AND, OR and XOR) that the optimizer never moves, merges or removes.
   - The processor's instructions: a function of `std` that the processor does at once (`math.sqrt`, `abs`, `copysign`, `floor`, `ceil`, `trunc`, `round`, `round_even`, `fma`, `popcnt`, `ctz`, `clz`) has a body in Strata, which is what it means, and is that instruction in a built program, giving the same for every input.
   - The processor: `std.cpu` gives `can_run()`, whether the processor has what every program needs (a program asks that itself before `main`; an object file another linker links does not); `features()`, a record of the extensions the processor has and the system enables (SSE2 to SSE4.2, POPCNT, LZCNT, BMI1/2, AES-NI, PCLMUL, SHA, RDRAND, RDSEED, ADX, MOVBE, CMPXCHG16B, AVX, AVX2, FMA, F16C, AVX-512 F, BW and VL, each AVX one only where XCR0 says the system saves its registers, and the maker's name), read from `cpuid` on the first call and kept; `cpuid(leaf, subleaf)` and `xcr0()` themselves; `cycles()` (`rdtsc`); and `prefetch(p)` (`prefetcht0`); and, on blocks of `[16]u8`, the steps of AES (`aesenc`, `aesenclast`, `aesdec`, `aesdeclast`, `aesimc`) and the product with no carry (`clmul_low`, `clmul_high`, `clmul_cross`), each one instruction, which a program that has one asks for before `main` with the rest, and which run when compiling too. The compiler makes `cpuid`, `xgetbv`, `rdtsc` and `prefetcht0` one instruction each, which the optimizer never merges or removes; a prefetch changes nothing a program can see, so the optimizer keeps what it knows of memory across one. None of those four runs when compiling. Test `features()` before using the AVX SIMD intrinsics.
   - Built-ins are written as calls and are listed in one table in the compiler (`src/builtins.rs`), which editor completion reads: `sizeof`, `alignof`, `offsetof`, `type_info`, `embed`, `assert`, `panic`, `unreachable`, the intrinsics above, and the `std.bits` and `std.atomic` functions the compiler provides. `type_info(T)` gives a `*reflect.TypeInfo`, a read-only description of `T` written into the program when compiling, only for the types asked for and the types they reach: its kind, name, size and alignment, a record's fields with their names, offsets and descriptions (and a bit field's bits), a choice's or error union's variants with their tags and values, an array's, slice's, pointer's or optional's element, an array's length, where an optional keeps whether it has a value, and a distinct type's base. A type's name and its fields are read from it (`type_info(T).name`, `.fields[i].offset`); `type_name` and the `field_*` queries were retired for it. The compiler loads `std.reflect` for it, and it is read when compiling too, in constants, array lengths and module `assert`s. `std.reflect`'s `Any` is a value seen through its description (`reflect.of(&x)`), walked with ordinary loops over `a.info.fields` and with `field`, `element`, `target` and `variant`, read with `int`, `float`, `bool` and `text`; `fmt.write_any(w, a)` writes any value, so one procedure prints every type. `==` and `!=` compare records, tuples, arrays and choices, by code the compiler writes for each shape of type: text inside them by its contents, pointers by their address, floats by their value (`0.0` equals `-0.0`), padding left out; an overlay or interface, or a value holding one, is refused when compiling, as is a slice, or a value holding one; a `str`, or any distinct type made from a slice, is compared by its contents. `hash.of` and `hash.keyed` (`std.hash`), written the same way, hash alike what `==` finds equal, and `std.map`'s `HashMap[K, V]` and `std.set`'s `HashSet[K]` hold keys of any type `==` compares. Formatted output is built on it: `fmt.print("n = {}, hex {:x}", n, n)`, `fmt.println`, `fmt.write(w, ...)` into any `io.Writer` and `fmt.format(alloc, ...)` for a new string take a format written in the call and any number of values of any type. They are functions as any other: one whose last two parameters are `f: str, args: []fmt.Arg` is called so, a method and a program's own too, and hands both on with `fmt.write(w, f, args)`; `std.log`'s `Logger.info(tag, "{} in {} ms", n, ms)` is one. Values made into a `[]fmt.Arg` elsewhere are handed on as they stand and not checked again: a place with no value left stops the program. At the call the compiler checks the format against the values: as many places as values, and each place's format fit for its value. A place is `{}` or `{:[[fill]align][+][0][width][.decimals][type]}`: `x`, `X`, `b` and `o` write an integer in base 16, 2 or 8, `e` a float with a power of ten (`1.5e3`), `.N` a float with `N` decimals (rounded), `+` the sign of a number not below zero too, a width pads (numbers to the right, anything else to the left, unless `<`, `>` or `^` says), and `0` pads a number with zeros after its sign; `{{` and `}}` are braces. Text is written as it is; inside a record or array, quoted, as `fmt.write_any` writes it. A float with no decimals given is written as the shortest text that reads back as it, by its own width (`0.1`, `0.30000000000000004` for `0.1 + 0.2`, `0.1` for an `f32` 0.1, `1.5e-7`, `-0`); `{:.N}` keeps `N` decimals. `std.num` reads floats exactly (the nearest, ties to even) and integers of every width and base (`parse_f64`, `parse_f32`, `parse_int[T]`, and `_prefix` forms that read from the start of a longer text); its table of powers of five is computed when compiling. A built-in's name followed by `(` is the built-in; a function of the same name is called as `(name)(...)`.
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

Run `strata lint file.str` to check the file and see optional style hints. The `redundant_snode` hint identifies groups whose members work in their existing order without the wrapper. An earlier member calling a later one makes the group useful, even when the call goes only one way. Generic bodies are checked conservatively because other modules can instantiate them. The `redundant_cast` hint marks a cast to the type the value already has, such as `x as i64` where `x` is an `i64`; a cast in a generic function or a generic type's method is left alone, since it may change the type for some instantiations. The `catch_is_try` hint marks `catch |e| { return err(e) }` in a function whose error type is `e`'s, which is `try`. The `redundant_types` hint marks a list of type arguments that the arguments or the place say already: `let v: vec.Vec[i64] = vec.Vec.new[i64](a)`. Four are about patterns: `match_is_eq`, `chain_is_match`, `same_arms` and `test_in_pattern` ("Patterns", below). In an editor, each hint comes with a fix, except a `catch` whose handler holds a comment, which the fix would delete. Hints exit successfully. Type and syntax errors still fail the command.

Start the editor server with `strata lsp --lint` to display these hints beside the errors and warnings `strata check` finds, which the server shows with or without `--lint`. The **Remove the snode wrapper** quick fix edits only the selected group and preserves its members and comments.

## Optimizer & Backend Pipeline

- **IR Passes**: what is never reached is dropped first (tree shaking); a function given a function that is known, which it calls in a loop, is made for it, so `sort.sort(xs, by_size)` holds `by_size` and calls nothing (`src/made_for.rs`; not in a `--debug` program); a function or interface kept in a field or handed on, where the whole program puts only one there, is known at the call (`src/only.rs`); then the program is walked once, callees first (`src/inline.rs`): each function is optimized, has what it calls written into it where that pays, and is found pure or not, shown by `strata ir`. A function's own passes (`src/opt.rs`): tail calls, stack slots kept in registers, a local whose address is taken too, up to where it is (`src/early.rs`), the fields of a record a loop goes back to held in registers (`src/held.rs`), a record read where it lies and not copied first, when nothing may write there before the last read of it (`src/lie.rs`), constants and branches folded, what is asked of a comparison's answer made the comparison (`cmp(a, b) < 0` is `a < b`, `src/asked.rs`), repeated calculations and loads done once across blocks (`src/once.rs`), what does not change moved out of loops, small loops unrolled, loops whose turns do not wait for each other worked as rows, several turns at a time, with an `if`, a total or items side by side among them (`src/turns.rs`), loops that look for something asked once for four turns whether there are more (`src/opened.rs`), dead code removed. A pure call with constant arguments is worked out when compiling (`src/known.rs`). Then bytes joined and loops that copy or clear widened (`src/joined.rs`), addresses stepped (`src/stepped.rs`), choices made with no branch (`src/choices.rs`), the tests a `match` was laid out as (`src/ir/pattern.rs`) made one test of a bit, a table of values or a table of jumps, with arms that do the same made one (`src/alike.rs`), and the blocks laid out (`src/layout.rs`).
- **Codegen**: Register assignment from exact value lifetimes (`src/codegen/regalloc.rs`). Values are taken in order of loop-weighted use and each gets a register none of its conflicts holds. A function may write over `RAX`, `RCX`, `RDX`, `R8`–`R11` and `XMM0`–`XMM11` and saves the others it uses (`RBX`, `RSI`, `RDI`, `R12`–`R15`, `XMM12`–`XMM15`). Functions are written callees first, so a value needed after a call may stay in any register the function called does not write. Windows has a call keep `XMM6`–`XMM11` too: a call of foreign code is taken to, and a function that foreign code calls saves them. A record of at most four numbers, at most two of them not floats (`?T`, `str`, a slice, a pair, `T ! E`, four `f32`), comes back with each in a register of its own (`RAX`, `RDX`, `XMM0`–`XMM3`; `src/given.rs`), any other through a hidden pointer. `RBP` is kept for the frame only where the frame is reached often. Parameters stay in the registers they arrive in when they can, and call arguments are moved into place in an order that loses none. Every assignment is checked independently before code is emitted, and every instruction as it is. A loop's question is written at its bottom, and an innermost loop is placed so that its jumps cross no 32-byte boundary and, where it is short, so that it is in one cache line.

## Standard Library (`std/`)

What a programmer expects to find, and what depends on how the compiler works. That most languages have a thing is a reason to add it, and what a program does not use adds nothing to it. A kit is in effect somebody else's library, and its interface may move freely; `std` changes with the compiler and is tested with it. Where only a part of a kit leans on the compiler, that part is here and the kit uses it. Nothing is in both. Domains, formats, protocols, ciphers and the rest are in `kit/`. The list is written by `strata doc std --into SPEC.md` from each module's `//!` documentation:

<!-- begin: strata doc std -->
- `algo`: Pure-Strata monomorphized generic slice algorithms with zero-cost function-pointer callbacks.
- `assertion`: What a failed `assert` prints, to standard error: the line `file:line: assert(text) failed`, then the values its condition compared, then the message given to it, and the program stops.
- `atomic`: Atomic operations: reads, writes and read-modify-writes of a value that other threads may be using at the same time, each done in one indivisible step.
- `base64`: Bytes as text of 64 letters, four letters for three bytes, and back (RFC 4648).
- `bin`: Zero-copy little-endian & big-endian binary Reader and dynamic Writer, for integers, `f32` and `f64` (as their IEEE 754 bits), bytes, strings and LEB128.
- `bits`: Shifts and rotations defined for every amount, the high half of a product, the quotient of a number of two words, and a number's bytes turned round.
- `bitset`: Compact 64-bit word-packed BitSet accelerated by hardware popcnt/ctz.
- `bitstream`: Variable-width bit-level stream reader & writer (`BitReader` / `BitWriter`).
- `buf`: Growable contiguous streaming byte buffer (`ByteBuf`) for network & IPC framing.
- `bytes`: Ordering, searching, counting and copying bytes, `[]u8`.
- `chain`: `Chain`: a list through records that stay where they are, such as a `std.pool`'s, by a `Link` each has as a field.
- `chan`: `Chan[T]`: a line of at most so many items that any number of threads send into and receive from, each waiting while it is full or empty, until it is closed.
- `cli`: Structured CLI flag & positional argument parser.
- `clip`: Native Windows clipboard text utility backed by `user32.dll` and `kernel32.dll`.
- `cmp`: Comparing as functions: of two arrays they answer an element at a time.
- `complex`: Numbers with an imaginary part, of `f32` or `f64`.
- `console`: What goes to a standard stream and comes from it, where the stream is a console.
- `cpu`: What the processor running the program can do, and those of its instructions that are written by name.
- `date`: Native Windows UTC wall-clock (`GetSystemTime`), proleptic Gregorian calendar math (Howard Hinnant's O(1) civil/days conversion), Unix epoch conversion, and ISO-8601 `"YYYY-MM-DDTHH:MM:SSZ"` formatting & parsing.
- `deque`: Generic dynamically growable double-ended queue (`Deque[T]`) backed by a power-of-two ring buffer.
- `dlls`: The DLLs a program brings with it, loaded before `main`.
- `dynlib`: Native Windows Dynamic Library Loader (`LoadLibraryW` / `GetProcAddress` / `FreeLibrary`).
- `env`: The command line's arguments, environment variables, the current directory, and the user's own folders.
- `flags`: A set of a choice's variants, held as bits: options, permissions, states that go together.
- `fmt`: Formatted output and a growable `StringBuilder`: `fmt.print("n = {}", n)` writes each value through its type's description, with the format checked against the values when compiling.
- `fs`: Files and folders: a whole file read or written at once, or a `File` open to be read and written in parts.
- `hash`: A value of any type hashed: `of(&a)`, quick, for a table, and `keyed(k0, k1, &a)`, which nobody without the key can foresee; the compiler writes both for the type, as it writes `==`.
- `heap`: Generic binary Heap[T] priority queue, ordered by the comparator `std.sort` takes.
- `hex`: Bytes as text, two hexadecimal digits each, and back.
- `hmac`: HMAC (RFC 2104), which says who sent a message by a key both sides have, and PBKDF2 (RFC 8018), a key from a password.
- `io`: Standard input and output, `Writer`, what bytes are written to, `Reader`, what they are read from, and any reader's lines.
- `iocp`: Native Windows I/O Completion Ports (IOCP) async event loop.
- `iter`: The iteration protocol.
- `jobs`: A fixed pool of threads that shares out work, and memory of each thread's own for as long as a job needs it.
- `json`: JSON (RFC 8259), to and from your own types without a line of code for them, or as a tree of values for what has none.
- `log`: Structured leveled logger built on std.fmt, std.time, and std.io.
- `map`: Maps: `HashMap[K, V]` is the one to reach for: its entries stand in a row in the order they were put, so its contents are a slice.
- `math`: Floating-point and integer math and bit counting, the floating-point results the same bits on every machine, in every build and when compiling (SPEC.md, "Floating point").
- `mem`: Manual memory allocation (Win32 HeapAlloc / VirtualAlloc), structural Allocator interface, and Arena bump allocator.
- `mmap`: Native Windows zero-copy memory-mapped files via CreateFileMappingA / MapViewOfFile.
- `net`: Networking over TCP and UDP, IPv4 and IPv6: addresses, looking a name up, connecting within a time limit, listening, and waiting on many sockets at once.
- `num`: Numbers as text, and text as numbers, exactly: floats as the shortest text that reads back as them (`format_f64`, `format_f32`), floats read to the nearest (`parse_f64`, `parse_f32`), and integers of every width and base (`parse_int[T]`).
- `path`: Windows-native path manipulation (handles both '\' and '/').
- `pipe`: Native Windows Named Pipes IPC (`\\.\pipe\...`) built on `kernel32.dll`.
- `pool`: Slots that keep their place: `Pool[T]` gives a handle for each value put in, which finds it in one step and is refused once the value is gone.
- `proc`: Native Windows child processes: a command as a list of arguments, quoted as `env.args` reads them back; its standard streams inherited, piped or sent nowhere; its working directory and environment; waiting with a time limit, killing, and capturing its output and errors apart.
- `rand`: Random numbers: a fast generator that gives the same ones from the same seed, shuffling, and random bytes from Windows, good enough for keys.
- `reflect`: Types described when compiling: `type_info(T)` gives `T`'s `TypeInfo`, and an `Any` is a value seen through its description, walked with ordinary loops, so one procedure can read any value.
- `reg`: Native Windows Registry reader backed directly by `advapi32.dll`.
- `regex`: Regular expressions, in time in proportion to the text whatever the pattern: none can make a program hang.
- `ring`: Generic power-of-two circular RingBuf[T] with O(1) bitmask wrap-around.
- `set`: Sets, each the map of its kind from its keys to nothing: `HashSet[K]`, of any `K` `==` compares, held by value, and `StrSet`, of text, which keeps copies of its keys, whose keys are a slice, `items()`, in the order they were put; and `BTreeSet[K]`, whose keys are kept sorted.
- `sha2`: SHA-256, SHA-384 and SHA-512 (FIPS 180-4), in one call or in pieces.
- `sort`: Sorting in place, ordered by a function it is given, which a release build writes into it where it is known.
- `special`: The functions `std.math` leaves out: the error function and its complement and inverse, the gamma function, its logarithm, slope and ratios, the beta function, and the normal distribution's area and its inverse.
- `spsc`: Pure-Strata lock-free single-producer, single-consumer ring queue (`Spsc[T]`).
- `stack`: Deep calls on a stack of their own: `stack.run(size, f, ctx)` calls `f(ctx)` on a fresh stack that may grow to `size` bytes and returns when `f` does, for recursion deeper than the thread's stack allows.
- `str`: String comparison, searching, trimming, splitting and case conversion.
- `sync`: Native Windows OS threads, and what they share: a `Mutex`, an `RwLock`, a condition variable (`Cond`), an `Event`, a `Semaphore` and a `Once`, all on kernel32.dll's slim reader/writer locks, condition variables and one-time initialization.
- `sys`: Native Windows system information built directly on Win32 `kernel32.dll`.
- `term`: The console: its size and title, text in colour, the cursor, and keys as they are pressed.
- `testing`: What a test may ask for (REFERENCE.md §11): an allocator that checks every block comes back at the size it was given out, a folder of the test's own, made-up inputs, and fixtures read from the project.
- `testreport`: What a test that fails prints, to standard error: where, what was asked, each value that was compared as `{}` of `std.fmt` writes it, and the variables of the loops around it.
- `testrun`: The runner inside a test program, which the compiler gives every program `strata test` builds.
- `time`: A clock that only goes forward, in nanoseconds, a stopwatch, and sleeping to a deadline.
- `trace`: What a program says when it stops on its own.
- `u128`: Pure-Strata 128-bit integers: unsigned `U128 { lo: u64, hi: u64 }` and signed `I128`, two's complement, with the same methods.
- `url`: URLs as RFC 3986 has them: taken apart, put together, and worked out from the one they stand in; queries; and `%20`.
- `utf8`: RFC 3629 strict UTF-8 validation, decoding and encoding, and text to and from UTF-16: exactly, or as Windows' calls want it.
- `uuid`: UUIDs (RFC 9562): a random one, one whose order is that of the time it was made, and the text of 36 characters.
- `vec`: Generic dynamic array Vec[T], in memory from the allocator it is made with.
- `vmath`: Math over slices, under `std.math`'s names: `vmath.sin(out, xs)`, `vmath.sum(xs)`, `vmath.dot(xs, ys)`, `vmath.min_element(xs)`.
- `win32`: Lowest stratum: direct Windows kernel32.dll FFI bindings.
- `windows`: Win64 raw bindings, generated by tools/gen_windows.py from Microsoft windows-sys 0.61.2.
- `winsock`: Raw ws2_32.dll functions, for `std.net`.
- `workdeque`: A work-stealing deque (Chase and Lev, in the form of Lê, Pop, Cohen and Zappa Nardelli, 2013, for weak memory): one thread, the owner, pushes and pops work at the bottom; any thread steals from the top.
- `zone`: Local time and time zones: the zone where the program runs and any by its name, `Europe/Vienna` or Windows' own, a time read on a zone's clocks and a reading on them as UTC.
<!-- end: strata doc std -->

What a function promises is said in its comment, and so is what it costs where that helps to choose or would surprise. A time given there is of a release build on one core of an i5-9600K of 2018, by itself in a loop, its data in the cache: what stands beside another function's is the point of it, not the number.

Memory is had through `mem.Allocator`: `alloc(size, align)` gives `size` bytes aligned to a power of two, or `null`, with undefined contents; `resize` grows or shrinks a block in place only, saying whether it could; `free` takes the size and alignment the block was allocated with. 0 bytes are never an allocation: `alloc` gives an address that is only aligned, and `free` does nothing with it. A local is cleared unless it is given a value; `mem.unfilled[T]()` is room for a `T` that nobody has filled, at no cost, to be written before it is read, and with `--debug` it holds a pattern that is easily known. `std` provides `HeapAllocator` (the process heap, not zeroed), `PageAllocator` (`VirtualAlloc`), `Arena` (growing by chaining blocks from another allocator, or the process heap, freed together), `FixedArena` (over a caller's buffer, never growing), and `LocalAllocator` and `CoTaskAllocator` for memory Windows' `LocalAlloc` and COM families hand over or take back. `std`'s own temporary memory, such as a path converted for a Windows call, comes from each thread's scratch arena through `mem.alloc_temp(n)` and `mem.free_temp(p)`: given back in reverse order it is reused at once, and when the last temporary is given back so are the arena's blocks.

Every `std` collection takes its allocator once, when it is made (`Vec.new[i64](&mem.heap)`, `StrMap.new[V](&arena)`), and makes every allocation and free through it; `mem.heap` is the process heap, shared by every thread. Making one allocates nothing until it holds something; there is no collection without an allocator. A map or set holds its keys as they are given; `StrMap` and `StrSet` keep copies of theirs. A function that allocates a result takes an `Allocator` for it, so the caller chooses where the result lives. A collection that cannot get memory stops the program; `try_reserve(n)`, of a `Vec`, a map or a set, returns `mem.AllocError` instead, for code that must cope. Growing, shrinking or freeing a collection ends its views; `--debug` builds count those changes and stop the program when two threads use one `Vec` or map at once.

An operation on a type a module defines is a method of that type, named without a prefix (`d.push_back(x)`, `t.get(k)`, `Rng.new(seed)`, `U128.from_u64(n)`), and anything else is a free function, also without a prefix (`str.trim(s)`, `fs.read_file(p)`). A name says what a function does and not how (`sort.sort`), and nothing has a second name. The same operation has the same name and kind of result on every type that has it:

- **Making**: `new(alloc)` makes what grows, and `with_capacity(alloc, n)` makes it with room for `n`; `new(alloc, n)` is only for what never grows. An order of the items comes before a size.
- **Size and contents**: `len()` (a field of a `Vec`), `is_empty` and `capacity`; `slice()` gives the items or bytes, and `as_str()` text.
- **One item**: `get` by index or key, `pop`, `peek`, `first` and `last` give `?T`, `null` when there is nothing, and so does `remove` by key or handle. Taking an item out by its position (`Vec.remove`, `Vec.swap_remove`) gives the item, and a position outside the collection is a bug, which stops the program in every build as a failed `assert` does: `get` is how to ask whether a position holds anything. `get_ptr` gives the place itself.
- **Putting in**: `push`; `insert` adds a key and value to a map and gives back the value it replaced, `?V`. A set's `insert` and `remove` say whether they changed anything, a `bool`. `push` onto what does not grow gives `false` when it is full; there is an error only where there is more to tell apart, as with a channel that may be full or closed.
- **Room**: `clear`, `reserve`, `try_reserve`.
- **Sets together**: `union_with`, `intersect_with`, `difference_with` change a set in place, and `is_subset` asks.
- **Order**: `compare` gives a number below, at or above 0, as `std.sort` takes it. Whether two values are the same is `==`; `eq` is there for collections, which hold pointers.
- **With data of one's own**: beside a function that is handed a function stands one that also hands it a value, `_with`: `sort.sort_with(ids, depth, order)`, `v.retain_with(now, keep)`.
- **Waiting at most so long**: the plain verb and `_within`, the limit last, in milliseconds, an `i64`: `t.join()`, `t.join_within(500)`.
- **Bytes and text to anything**: `write_some`, `write_str` and `write_byte`; `push` is for a collection's items. Text sinks share `std.io.Writer`, a structural interface: any type with `fn write_some(self, b: []u8) -> i64`, such as `fmt.StringBuilder`, `buf.ByteBuf` and `fs.File`, is one, and `fmt.write(w, "{}", x)` formats into it. `io.Reader` is the other way, `read_some`.
- **Ending**: `remove` takes away, `free` gives memory back, and `close` ends the use of something of Windows, such as a file or a socket.
- **The allocator** comes first in what makes a collection, in `std.mem` and before a format, and last anywhere else: `vec.Vec.new[i64](alloc)`, `fmt.format(alloc, "{}", x)`, `fs.read_file(path, alloc)`.

A `HashMap`'s and `StrMap`'s `entries()` and a `HashSet`'s and `StrSet`'s `items()` are slices, in the order their keys were put. The iterators are a `LinearMap`'s and `SwissMap`'s `entries()`, the `items()` of a `Deque`, `RingBuf`, `BitSet`, `Pool` and `Chain`, `str.split(s, delim)`, `str.words(s)` and `str.lines(s)` (views of `s`, a final line break ending the last line), `utf8.code_points(s)` (U+FFFD for a byte that starts no valid sequence), `fs.read_dir(path, alloc)` (each entry's name good until the next step; close the walk with `defer it.close()`), a `BTreeMap`'s `entries()` and `range(from, to)` and a `BTreeSet`'s `items()` and `range(from, to)`, in the order of their keys, and in the kit `Graph.neighbors(u)`.

## Win64 foreign data layouts

`type Bits = union { word: u32, bytes: [4]u8 }` defines an untagged C-layout union. All members begin at offset zero. Size rounds the largest member up to the union alignment. `Bits {}` clears the storage. `Bits { word: 42 }` clears the storage and initializes one member. A union literal accepts at most one member, and union fields cannot declare defaults. Reading another member interprets the same bytes according to its type.

A tagged union (`| A | B(T)`) starts with its tag, the number of the variant it holds counted from 0, in the fewest of 1, 2 and 4 bytes that number every variant: 1 byte for up to 256 variants. Each variant's payload follows, aligned as its fields need, and the union is aligned as its widest part: `| A(u8) | B(u8) | C` takes 2 bytes. An error union `T ! E` is a 1-byte tag, 0 for `ok` and 1 for `err`, then the value or the error at the alignment the larger of `T` and `E` needs: `u8 ! E` takes 2 bytes when `E` is a choice without payloads.

`packed(N) { ... }` and `packed(N) union { ... }` cap each field alignment at N bytes, but never below the `align(N)` of a record the field is or holds, as in C. Supported caps are 1, 2, 4, 8, and 16. Plain `packed` means `packed(1)`. Module-level arrays, records and choices are constants like any other (see "Constants").

A field written `flags: u32:3` is a bit field, as in C: that many bits (1 up to the type's width; a `bool` takes one) of a unit of its integer or `bool` type, placed as Microsoft's C compiler places them, so Windows structures such as `DCB` are described exactly. A bit field shares the unit the field before it is in while their types have the same size and its bits fit, filling it from the lowest bit; otherwise it starts a new unit, aligned as its type is (at most to a `packed` cap); any other field ends the unit. Directly in a `union`, a bit field starts at offset 0 and does not raise the union's alignment, as with Microsoft's compiler. Reading one gives its value (a signed type's sign spread), and writing one, by `=`, a compound assignment or a record literal, changes only its bits. A constant that does not fit is an error; any other value is cut to the width as C cuts it, and stops a `--debug` build. A bit field has no address, `offsetof` gives its unit's offset, and a `--debug` build's `.pdb` describes it to debuggers.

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

- **Declarations of foreign functions**: `extern "user32.dll" fn MessageBeep(kind: u32) -> i32`, or `extern "x.dll" win64 fn ...`. An `extern "dll" conv { fn a(...) fn b(...) }` block gives one library and convention to many declarations; mark members `up` individually. `extern "obj" fn` names a function in an object file the package lists (see *Object files*).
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

The other side may leave the upper bits of a narrow integer or `bool` undefined; Strata extends it where it reads it. A variadic argument must be a scalar or pointer: an 8- or 16-bit integer or a `bool` is widened to an `i32`, as C does it, and an `f32` is refused, for C reads an `f64` there: write `x as f64`.

**Errors from foreign code.** A C++ exception or a `longjmp` may unwind through Strata frames to a catcher further out; every frame carries unwind data, so the catcher finds the registers a call preserves as it left them. Strata's `defer` statements in the frames passed over do not run, as in C. A Strata trap inside a callback ends the process, as it does anywhere. Callbacks may run on threads Strata did not start.

**Data.** `extern "python3.dll" var _Py_NoneStruct: PyObject` imports a variable a DLL exports; `var` declarations may stand in an `extern` block beside its functions. `extern "obj" var name: T` names one defined in another object file. Such a name is the foreign variable itself, not a copy: reading, writing, `&name`, fields and elements all reach the memory the other side uses, and it sees every write. Imported data has a type and no initializer, and no calling convention. To call a function pointer it holds, copy it to a local first (`let h = hook` then `h(x)`).

**Unwind data.** Every function Strata compiles is described in the image's unwind tables, in executables and DLLs it links and in objects made with `--obj` (`.xdata` and `.pdata`), so an error raised in foreign code, a debugger or a profiler can walk through Strata frames however the program was put together.

**Objects for another linker.** An object made with `--obj` shows other objects its `up` functions, and a program's entry, and nothing else, so any number of them go into one program. What it calls in a DLL another linker finds as it does for C, in the DLL's import library (`kernel32.lib`), which it is given.

## Constants

A constant is an ordinary expression worked out when compiling, with the meaning it has when the program runs. One is required for a module-level `let` or `var`, an array length, a repeat count (`[0; N]`), a reflection index (`field_name(T, i)`), a module-level `assert`, and what `$` marks.

A constant may use numbers, `bool`s, characters, strings and their `.len`, embedded files, `null`, the `let` constants declared above it or imported, operators, `as`, `if` and `match`, record, array and choice literals, and fields and elements of other constants. A module-level `var` is never read when compiling, since it may change.

**A number with no type of its own** takes the number type that is wanted of it: one written out (`2.0`, `10`), a module-level `let` whose value is one and whose type is not written (`let RATE = 0.5`, `math.PI`), and arithmetic on those. Beside an operator's other side it is of that side's type, whichever side it is on: `2.0 * x` and `x * math.PI` are `f32` where `x` is. Where nothing says, a whole number is an `i64` and a float an `f64`. A whole number is of any integer type that holds it, and is refused for one that does not. A constant with its type written (`let RATE: f64 = 0.5`), a `var`, and a `let` in a function have a type of their own. A generic function's type is taken from its other arguments first: `largest(0.0, x)` is for `x`'s type.

`threadlocal var COUNT: i64 = 0` (also `up threadlocal var`) is a module-level variable each thread has its own copy of, starting from its initializer, through Windows static TLS: `&COUNT` is the copy of the thread that takes it, and ends with that thread. It works in programs, in DLLs (loaded at startup or with `LoadLibrary`), in `--obj` objects, whose thread-locals go in `.tls$` sections, and through `strata link`, which gathers them into one template and supplies `_tls_index` and the TLS directory unless an input (a C runtime) defines them. Only a `var` can be thread-local.

Any Strata function may be called in a constant: `let CRC32_TABLE: [256]u32 = crc32_table()`. It runs when compiling, with locals, loops, recursion, records, arrays, slices and pointers into them, generics and interface calls, and returns a number, record, array, choice or string. What it returns may hold a pointer that is null, or the aligned pointer of an empty slice (`mem.view[i64](null, 0)`), but no address into the memory it ran in, which is gone when the program runs. It may not call foreign code (which includes allocating with `std.mem`), read or write a module-level `var`, or use an atomic or vector intrinsic; and it may not run from inside its own body or `snode` group while that is being checked. A constant may run 100 million steps, 1000 calls deep, in 256 MiB. An error names the chain of calls that led to it: `` `X` -> walk (line 8) -> step (line 2): bounds check failed ``.

`debug_build()` is `true` in a `--debug` build and `false` otherwise, a constant of the build: code under `if debug_build() { .. }` costs nothing in other builds. A constant using it has the value it has in the build being made.

A `--debug` program checks as it runs, and stops with a message naming the file and line when a check fails: an integer result that does not fit its type, a division by zero, a shift outside the width, an index out of bounds, an iterator of a map or a `Deque` used after its collection changed, a collection used from two threads at once; a `let` or a parameter changed through a view of it (*What may be done through a view*); an integer made a `*T` (or `?*T`) with `as` that is not a multiple of `T`'s alignment; a `match` whose guard changed what it matches through a pointer, in a part a pattern has asked for; and a `match` on a choice whose tag is none of its variants (memory read as a choice it does not hold). `mem.heap` keeps a header before each block: a block freed twice, freed or resized at another size, or not given out by the heap stops the program; a fresh block is filled with `0xCD` and a freed one with `0xDD`, so memory never written, or written after a free, reads the same every run; and a freed block waits among the last 64 freed before it goes back to Windows, when a write after the free is found. A slice kept past a change of the `Vec` it views is such memory: nothing stops a read of it, which gives `0xDD` bytes, and `strata rails --memory` finds it. Every stop of a `--debug` program, these checks, `panic`, `unreachable` and a failed `assert`, then writes the stack, innermost first, as the file and line of each frame's statement (`std.trace`); code the compiler inlined shows as its own line and then the line of the call it was inlined at, and a call made last in a function is a jump, which leaves no frame of the caller's to show, only where such calls go round and may come back to it: a recursion as deep as it likes keeps its room.

**A program that crashes says so**, on standard error, in every build: the system's code and what it means where that is known, the address that could not be read, written or run, and then the calls that led there, innermost first. A `panic` says its message and then the same.

```
the program crashed: error 0xc0000005, reading address 0x0
    main.deep +0x1e7b
    main.main +0x1ecc
```

A release program shows each call as the function's name and its place in the program, a `--debug` one as its file and line; 32 of them at the most. A place is turned into a file and line by the program's `.pdb`, which every build writes, in a debugger or through `dbghelp`: it is how far past the start of the program the call is. The program still ends with the system's own code, which whatever started it sees. A windowed program (`gui`) shows the same text in a message box as well. A function the compiler put in line shows under the name of the one it is in, and one whose last act was a call may not show at all. It is done with the filter Windows calls for an exception nothing handled, so a debugger, and handlers of the program's own, come first; a program that sets a filter itself has its own in place of this one. A library sets none, being a guest in another's process. The names of a program's functions are in the program, for anyone who has it to read.

The checks a `--debug` build makes are always on: an integer result that does not fit its type, a division by zero, a shift outside the width, an index out of bounds and a `let` changed through a view of it are compile errors (`+%`, `-%` and `*%` wrap, as at run time). An `f32` is rounded to single precision at every step.

A module-level `assert(cond)` is checked when compiling, in source order, and a false one is an error: `assert(sizeof(Header) == 16)`.

**`embed("path")` is a file's contents, as if they had been written there as a text literal:** a `str`, or a `[]u8` where that is wanted (`let ICON: []u8 = embed("ridge.ico")`), which no program writes to and which compile time may use. The path is written out, from the folder of the source file it is in, and leads to one file inside the package: the folder of the nearest `strata.toml`, a shipped kit's own folder, or with neither the folder of the program's entry file. A path that leads out of it, a full path, a folder and a file that is not there are errors that give the full path looked for. A file is in the program once, however many places embed it, and starts at a multiple of 16, so that it can be read as wider numbers. It is an input of the build as a source file is.

**A fixed value is worked out when compiling, once, only if something uses it, and kept in memory that is only read.** It is written as a module-level `let`, or with `$` where it is used:

```strata
fn name_at[T](i: i64) -> str {
    return $names_of[T]()[i]      // one table for each T
}
```

`$` marks the first call after it, or an expression in parentheses: `$make()`, `$(a + b)`. It means what a module-level `let` with that initializer means, so it reads no local variable, is refused what a constant is refused, and cannot be assigned to (`var own = $make()` is a copy to change). In a generic function there is one for each set of type arguments. What follows the call is done to the fixed value when the program runs: `$make()[i]`, `$make().w`. A method called on it could be meant either way, so `$make().total()` is refused: `$(make().total())` fixes the total, `($make()).total()` fixes only what `make` gives.

A build works out only the values its program uses, so a table no one reads costs nothing, and one that would fail does not stop it. `strata check` and `strata test` work out every module-level constant and every `$` in the functions they check, and report one that fails though nothing uses it. A module-level `assert`, an array length and a value given to a generic are always worked out.

**A result that took long is kept for the next build,** in `strata-kept-values` under the system's temporary folder, and one nothing has asked for in 14 days is removed. It is kept under everything it could depend on: the contents of the file it is written in and of every file that one can see through its imports, where it is written, the compiler, and whether the build is a `--debug` one; for a `$` in a generic function, every file of the program and the types it is made for. So a changed file has it worked out again, and a first build and a later one give the same program. `strata check` and `strata test` use none: they work every value out, compare it with what is kept, and report a difference as an error. One that holds a function is not kept.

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

## Text, and a run taken as one value

A slice is a view: a pointer into a row and a length. **A type made from a slice with `distinct` is a run taken as one value**, and the declaration is where the program says so:

```strata
type Kids = distinct []Ty         // names `Ty` behind a slice, which may come later
type Ty = | Int | Tuple(Kids)     // the branches are part of the value

let k = nodes[0..2] as Kids       // a slice taken as one value
let row: []Ty = ^k[..]            // and the row it is made from
```

Two are equal when they have as many items and the items are equal, to any depth, and equal ones hash alike, so one may be a map's key; `k[a..b]` is a `Kids`; a loop over it gives its items. It owns nothing. One that holds itself is not a value, and comparing it does not end.

**`str` is the one the language gives, of bytes: one text, where a `[]u8` is a row of bytes.** Only the checker tells the two apart: they are laid out the same, sixteen bytes, and a program is the same code whichever it says. A text's items are bytes (`s[i]` is a `u8`, `s.len` counts them), and it makes no promise that they are UTF-8; `std.utf8` says whether they are. Neither is taken for the other, nor compared with it. Text to bytes is `^`, which means "as a row": `^s[a..b]`, `^s[..]`, or `^s[i]` with no end. Bytes to text is `as str`, a claim about them, so it is written. `^` is not written before a range of a slice, which is a row already.

**A literal takes the type it is given**, as a number does: `"abc"` is a `[]u8` where one is wanted and a `str` otherwise. A zero byte that its length does not count follows it, so that its row, `"name".ptr`, is C's text as it stands; this is so of a whole literal, when the compiler runs the code too, and not of a piece of one.

**A slice is not compared**, and neither is a record, an array, a tuple or a choice that holds one: whether its place or its contents is meant, it does not say. Two texts of which one is a literal of sixteen bytes or fewer are compared where the `==` stands, the length and then one or two words; any other two by one loop, `std.reflect`'s, which is the only one that compares bytes.

## Choices, and types described

**One `type` declares every choice,** whether or not its variants carry anything. A second declaration for the kind that carries nothing, as Odin and C3 have, was looked at at length: what a choice can do (`T.count`, `v.name()`, `v.text()`, `T.from`, `T.parse`, `loop v in T`) is in the program only where it is used, so a word to ask for it would save nothing. Each is the language's and not `std`'s, is reached through a type parameter too, and is there wherever it has a meaning: making a variant from a number or a text has one only where no variant carries a value.

**A variant's spelling outside the program is a text given to it where it is declared,** `Warn = "warn"`, or `(16, "busy")` with a number. One place says it for both ways, `v.text()` and `T.parse(s)`, so the two cannot drift apart as two lists can. `{}` prints a choice by its name, `Level.Warn`, whether or not it has a text: every value prints the way it is written in the source, and that stays one rule.

**`==` and a hash are written by the compiler, once for each shape of type** (`src/sema/alike.rs`), from one walk of it, so that equal values hash alike. Two types whose values lie alike in memory share one function. Generic code compares with `==`, and hashes with `hash.of`, there being no operator for it.

**`std.reflect` describes types to code that does not know them when it is written,** which is what writes any value (`std.fmt`). It has no second way to do what the language does. A serialiser walks a description when the program runs, as Go's does, or is written by hand for a type that matters: a loop over a type's fields with each field's own type, which would give one its speed, is left out for now, and nothing here stands in its way. The same is so of a heap for code run when compiling, whose result is of a size known beforehand, and of running that code compiled and not interpreted.

## Patterns

**A pattern is written as the value it matches is,** with names where parts are taken out and `_` where one is not wanted, so that there is no second notation to learn. `let` and `var` take any pattern that cannot fail, which is no list of forms but the question a `match` is asked already: whether it covers every value.

**What a name means is told by its look.** A capitalised name is a variant or a constant and never binds, so a variant misspelt is an error and not a new name that matches everything. A name in lower case binds, and is an error where it is also a constant in sight or a variant of what is matched, for a reader could not tell which was meant. In backticks it is compared with, whatever it is. A constant there is a pattern in full, its value being known; a variable is compared with when the program runs, and covers nothing.

**A bound name is a copy,** as a parameter and a loop's item are: replacing what was matched inside the arm leaves the name as it was. A view of a part, to change it where it lies, is marked, `&name`, and is refused where what is matched has no place of its own. What is matched by copy or by view is not told from its type, as in Rust, for nothing in the pattern would show it.

**Matching goes through pointers,** at the top and inside: `Node(Leaf(a), Leaf(b))` looks behind the two pointers a `Node` holds, as a dot on a pointer reaches a field of what it points at. A `?*T` is a `?T` first: `null`, or a pattern for what is pointed at.

**Of a `?T`, a name takes the value** where the `?T` is itself what is matched, `match x { null => a, v => b }`, and the `?T` whole where it lies inside another pattern, `Entry { next, .. }`. There a pattern for its value says that there is one: `Some` and `None` have no names.

**No float is a pattern,** being equal to one being seldom what is meant. There is no `is`, no `if let` and no pattern that runs code: a test for one variant is `==`, any other condition is a guard's, and the rest is a `match`.

**An arm no value can reach is refused,** as one is that repeats what the arms above it take together, by Maranget's test of usefulness. Arms that share some of their values are not: they are read in order. A last `_` is let stand where every variant is named already.

**A span in a pattern is `a..=b`, both ends included,** for an end left out could not name the largest value of a type. A field is written by its name alone in a pattern and in a record's literal both, `P { x, y }`: a pattern is the literal's spelling, so neither has a form the other lacks.

**A form from another language does not build, and the message says what is written here:** `Some(v)`, `Ok(v)`, `if let`, `1..5`, `default`, `case 1`, `->`, `1, 2 =>`, `n @ 1..=5`, `ref n`, `is`, and an assignment to a name a pattern binds. What a reader guesses at is then right or refused, and never something else in silence.

**Four hints of `strata lint` are for the reader,** each pair doing the same, by itself in the same code: a `match` on one value that carries nothing is `==` (`match_is_eq`); three or more tests of one thing with `==` are a `match` (`chain_is_match`); arms that do the same are one, joined with `|` (`same_arms`); a name bound and at once tested is the test, in its place (`test_in_pattern`). Each has a fix, and none is given where a comment would be lost by it, or an arm left that can never match. A `match` that ends in `_` with variants not named, and one of a single arm that takes something out, are not hinted at: the one is most of them, and the other is the form there is.

A loop's item, a parameter, and a span open at one end (`..=9`) are not patterns; nothing here stands against them. A loop's `&x` is spelled as a pattern's `&x` is and means the same, a pointer to the part.

## Missing values and failures

**A function's first line says what can come out of it.** To choose, ask whether anyone would want to know why not. If they would, it is a failure; a `false` that means "it did not work" is a failure in disguise.

| What can come out | Written | Example |
|---|---|---|
| A value, always | `T` | the length of a text |
| Yes or no, both good answers | `bool` | does this text start with a digit? |
| A value or nothing, and nobody would ask why | `?T` | look a name up in a table |
| Done, or why not | `void ! E` | delete this file |
| A value, or why not | `T ! E` | read this file |
| A value, or nothing, or why not | `?T ! E` | a setting: it may be left out, and it may be written wrongly |

A mistake in the program itself is none of these: `assert`, `panic` and `unreachable` stop it.

**Each thing to do about it has one way.** `try` hands a failure to the caller. `catch` uses something else, or does something about it here. `match` does something different for each outcome. `x == null` asks whether there is a value. `_ = call()` ignores the outcome on purpose. Trying again is a `loop` round one of these, `defer` tidies up however the function ends, and `errdefer` undoes work when it fails: `ok(null)` is no failure, nor is one that a `catch` dealt with.

**A failure must be used, passed on, or ignored with `_ =`.** Used means that its name appears again. `let r = write()` with `r` never read is an error and no warning, `let _r` and `let _` too, and so is a call whose tuple or record has a failure in it. A hint can be passed over, and a failure lost is the costliest mistake there is here: [of the worst failures of large systems](https://www.usenix.org/conference/osdi14/technical-sessions/presentation/yuan), nearly all began with one the program had noticed and then handled badly. The rule cannot tell whether a failure was used well, nor does it see one looked at on one path and not on another. What says that it ignores one is allowed: `catch {}`, `catch 64`, `err(_) =>`, and `_` for a part, `let (n, _) = both()`. A `?T` or a `bool` may be dropped: refusing that would refuse over 800 places, most of them harmless.

**A branch gives a value or leaves,** with `return`, `break`, `continue`, `panic` or `unreachable`. Leaving is a branch and never a part of a larger expression, so `f(return 1)` is refused, and the place where a function may leave is the start of a branch or the end of its block.

**A loop over what may fail says `try`,** `loop try x in it`: a failure leaves the function as any `try` does. Without the word it is refused, and with it over what cannot fail too, so that `try` always means something. To skip an item that failed, the loop is written out, with `it.next() catch { ... }` in it.

**In `std`, what stops short says so.** A folder's list that Windows breaks off fails and does not look complete. A line whose end could not be read is no line. A `Buffered` writer that has failed stays failed: it takes no more, and every `flush` says so, since an empty buffer proves nothing about what went through it. So a program flushes before it says that it worked. `FsErr.Busy`, another program has it open, is apart from `Denied`, since trying again helps for the one and never for the other.

**What a failure holds.** A kind can hold details, `NotFound(str)`. A text in it is looked at and not kept, so it must live as long as the failure does; one that points into the failing function's own memory is refused.

**A new kind of failure is told to everyone who lists them:** each `match` that does is refused until it has an arm for it. Everything is built from source, so that is a help. One that ends in `err(e) =>` has said that it treats the rest alike.

**What is left out, and why.**

| Left out | Why |
|---|---|
| `ok(null)`, `ok(n)` and `err(e)` as three arms, with `n` the value itself | `n` would go from a `?i64` to an `i64` with an arm above it, without a word. It saves one check for null |
| Refusing a failure that is written over before anyone looks | the compiler would have to be sure that no path looked, and there was no such place to gain by it |
| Refusing `catch 64` where the value may be missing | a `T` is taken wherever a `?T` is wanted; an exception here would refuse 7 right uses and no wrong ones |
| `?` or `try` to hand on "nothing there" | an `if` says it plainly |
| `else` or `orelse` for a missing value | a second way to write a `match` of two arms |
| Joining two sets of kinds, `A \| B` | a type with a kind for each says it, and says which step failed |
| Turning one failure into another by itself | a second place for a `FileErr` in a type would change, or break, code elsewhere. `catch \|e\| return err(LevelErr.BadFile(e))` is one line, and a function does it where it is needed often |
| Noting where each failure began | every result would grow. What went wrong, and with which file, tells more, and `panic` says where |
| Exceptions | a function could leave from any line, unmarked |
| `main` that can fail | the program decides what to tell its user, and what number to end with |

## Loops

**`x` is a copy, `&x` is the item.** `loop x in xs[..]` gives each turn the item as it was when the turn began: what the turn writes to `xs[i]` does not change `x`, and `x` is not assigned to. `loop &x in xs[..]` gives a pointer to the item where it lies, which is written through (`x.* = 0`, `x.hp -= 1`) and is good after its turn for as long as the items are: `if x.* > best.* { best = x }` finds the largest. It needs items that lie in memory, a slice. That a plain `x` is a copy is what it means and not what it costs: the compiler reads the item where it lies wherever nothing changes it before the last read (`src/lie.rs`), so the plain form is not the slow one. A `--debug` build makes the copy, and stops where a method or an address changed it, for the program meant the item.

**A range counts up.** `a..b` is without its end and `a..=b` with it. One written backwards, `10..0`, is refused, since it holds no number and looks like counting down; one that comes out backwards as the program runs has no turns, and `5..5`, which code made for every size comes to, has none either. `a..=b` is `a..b + 1` from the start, which costs nothing, and for which the largest `i64` cannot be counted through: written out it is an error, otherwise a `--debug` build stops. The end is worked out once, before the first turn.

**Down and in steps are functions,** `iter.down(n, 0)` for `n - 1` to `0` and `iter.step(0, n, 4)`, since a loop takes anything that gives out items. They cost what the loop written by hand does, or less: a sum or a move through a slice by `iter.down` is done several turns at a time, and one that counts its own `i -= 1` is not.

**What is left out, and why.** A loop gives no value: a function with `return`, or a `var` before it, says so. There is no `else` for a loop that ran to its end, which Python has and its author would leave out another time. Two lists are gone through by number, which says what happens where one is shorter. A pair is not taken apart in the loop's line: some 20 loops would use it, and `let (a, b) = x` is one line. A slice keeps to `xs[a..b]`: 45 of 7,800 would use `..=`.

**A list that grows inside its own loop may move,** and the loop goes on reading where its items were. It is the mistake of any slice of a `Vec` kept while the `Vec` grows, which `strata rails --memory` finds and no build does.

## Addresses, and the block they end with

**An address is not kept longer than what it points to.** What is made in a block, a loop's turn included, ends with it, so its address may not be put in a local that goes on, nor handed to a function that would put it there: `last = &b` and `list.push(&b)` are both refused where `b` ends first. A value with no name, `&P { x: 1 }` or `[a, b][..]`, is made in the block it is written in. It is the check that refuses to `return` the address of a local, asked of each block (`src/escape.rs`). It sees through the functions called, and covers a view of what a `defer` of the block frees. To keep a thing, keep the thing: a list of `Ball`, or `&xs[i]` into what goes on.

**It is asked of where an address is put, and not of whether it is read again.** `kit.compress.zip` had a record left holding the address of what had ended, and nothing read it after; that is refused too, for the next line written may read it. An arena may be given such an address, nothing being read out of an arena by itself.

**What it does not see** is an address a function gives to another that keeps it past the return, which most often is right (`parallel_for` is done with it before it returns), one passed through a function value, and one kept as a number. `strata rails --memory --exact` finds the wrong ones as they happen.

## Maps

**There are four maps because no table is best at everything,** and what a program will ask most is not known here. `HashMap` keeps its entries in a row with buckets beside them: walking it is walking a slice, a large value costs no empty room, and it keeps the order put, so it is the one to reach for and the one the sets and `StrMap` are made of. `LinearMap` holds a key in its slot, so finding one that is there reads one place, however large the table. `SwissMap` keeps a byte of hash for each slot, so telling that a key is absent reads almost nothing. `BTreeMap` is for when the order of the keys is the point; the same order on every run is no reason for it, since `HashMap` gives that. The three hash maps have the same functions, so that one is changed for another by changing its name, and each says beside its declaration what it is good at and what it promises. There are no sets over `LinearMap` and `SwissMap`, and none that own text: three tables each with its own would be twelve types.

**A plain map cannot be flooded, and nobody has to remember to ask.** Its hash is keyed by numbers taken at random once a run. That costs some 6 ns a key, and `new_fast` is for a program that would have them back; it watches how far its keys land from their buckets, farther than honest keys ever do, and turns keyed by itself. `LinearMap` and `SwissMap` keep the quick hash and say they are not for keys from outside: their order is the hash's, and a random key would make it another on every run.

**`remove` is the quick one on every map,** the last entry of a `HashMap` moving into the gap, and `remove_in_order` keeps the order. `Vec` has it the other way about (`remove` and `swap_remove`), as a reader of each expects: taking a key out of a map costs the same at any size in every other language.

**An order is a function, `cmp`,** as `std.sort` takes it, given when a `BTreeMap` is made. In a `BTreeMap` two keys are one when `cmp` gives 0 for them, whatever `==` says.

## What may be done through a view

A pointer, a row and a slice are views: each says where something is, and none says whether it may change. `let` and a parameter hold for the name alone: `p.x = 5` on a `let p` is refused, and a function given `&p` or `a[..]` may write there. Nothing in a type says that it does. What is checked:

- **A constant written**, a literal's bytes or a module-level `let`, stops the program in every build, saying that a constant was written; a `--debug` build writes the stack too. Running the code itself, the compiler refuses it.
- **What cannot be assigned to, changed through a view of it** (a `let`, a parameter, a loop's copy of an item or the number it counts by, what a pattern or a `catch` binds), stops a `--debug` build when its scope ends, on whichever way out, after what was deferred in it: "`let a` (main.str:4) changed before its scope ended". Such a build keeps a copy of each one whose address, row or slice the function takes. Other builds do not look, as they do not for a sum that overflows. What is to change is a `var`.
- **A `str` is not written through**: assigning to `s[i]` and `&s[i]` are refused. `^s[..]` gives its bytes, to write where they may be.

## Arithmetic on arrays

A fixed array of numbers is a vector: `[3]f32` a place, `[4]u8` a colour. There is no other type for one.

**The operators work element by element**: `+`, `-`, `*`, `/` and unary `-`, and for whole numbers `%`, `+%`, `-%`, `*%`, `&`, `|`, `^`, `~`, `<<` and `>>`, each also with `=` after it, on two arrays of one length and number type, each element with the one in its place: `[1.0, 2.0] * [3.0, 4.0]` is `[3.0, 8.0]`. A number on either side stands for an array of it: `p + v * dt`, `2.0 * v`. Each element is what the operator gives for two numbers, with the stops of a `--debug` build. An operator never puts elements in different places together, and arrays of different lengths or number types do not mix. `==` and `!=` compare whole arrays and give one `bool`; `<`, `<=`, `>` and `>=` are not for arrays, and no operator but those two is for an array of arrays. A slice has none.

Everything in the expression that is not arithmetic on arrays is worked out once, first, left to right; then the elements. No array is made in between. What is assigned to may be among what is read: `v.yx = v.xy` and `v /= v[0]` do what they say.

**A function of `std.math` or `std.cmp` takes an array as it takes a number**, an element at a time, where its arguments are all of one number type, or a `bool`, and its result is that type or a `bool`: `math.sin(v)`, `math.max(v, 0.0)`, `cmp.lt(a, b)`, which gives a `[N]bool`, and `math.select(c, a, b)`, whose `bool` takes a `[N]bool`. A number stands for an array of it here too, and a `bool` for an array of it. One given an array it does not take so is refused at the call. `math.mul(a, b)` is the product of two matrices, or of a matrix and a vector, by what `b` is. One that gives two results or takes another type beside is called for one element at a time, and so is a program's own function: that a call goes over an array is said by a loop.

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

**A copy gives what its source held before it.** `to.* = from.*`, and `a[i] = b[j]` of a record or an array, leaves in `to` what `from` held, though the two lie over each other in part (two `*[5]f64` into one longer array, one element apart), as arithmetic on them does. `mem.copy_bytes(to, from, n)` goes from the first byte to the last, and is for places that are apart or where `to` comes first.

It is the same in an optimized build, in a `--debug` one and when worked out while compiling. Where no part can tell, the compiler may do the work in any order.

## Floating point

`f64` and `f32` are IEEE 754's binary64 and binary32. `+`, `-`, `*`, `/`, `math.sqrt`, and the conversions written with `as` to a float, give the exact result rounded to the nearest (ties to even), as IEEE 754 requires; an `f32` is rounded to single precision at every step.

**A float made a whole number with `as`** goes toward zero and stops at the type's limits: `-2.9 as i32` is -2, `300.7 as u8` is 255, `-1.5 as u64` is 0, `1e30 as i64` is the largest `i64`. A NaN gives 0. Every build gives the same, and so does working it out while compiling.

**Every floating-point operation and every function in `std.math` gives the same bits on every machine Strata runs on, in an optimized build and in a `--debug` one, and when worked out while compiling.** A NaN is included: of two NaN operands, the first operand's comes out, whichever way round they are written. Where a float's bits become data (`math.f64_to_bits` and `f32_to_bits`, `std.bin`'s writing, `std.reflect`'s hash), every NaN is the one NaN, `0x7FF8000000000000` (`0x7FC00000` for an `f32`); only a copy of its bytes keeps its own. So a replay, a game kept in lockstep across machines, a table computed when compiling and a test's expected output hold everywhere. What keeps it:

- No function chooses its code by the processor for a floating-point result.
- The compiler never fuses `a * b + c` into one operation, and never changes which values an operation combines or in what order. It may work several elements of an array at once, where none meets another: each gets the bits it would have alone.
- No approximate instruction (`rcpss`, `rsqrtss` and their kin, whose results differ between Intel's and AMD's processors), no x87 instruction, and no call to the C runtime or the system is used for a floating-point result.
- The compile-time interpreter carries out the same operations in the same order.
- A new target keeps the same rules.

`std.math`'s tests hold, for each function, a digest of its results on a fixed sequence of inputs, worked out when compiling and when running, in both kinds of build, and compared with a value written in the test; a backend test checks that no approximate or x87 instruction is emitted, and no fused one where no `math.fma` is called. A function's results may change from one version of Strata to the next, to make it more accurate or faster. What holds in every version is that it stays true to itself: the same bits on every machine and in every kind of build, and within the accuracy its documentation gives. Each such change is named in the roadmap's Progress Log, so a program that keeps results from one version to compare with another (a recorded replay, a saved simulation) knows which functions moved. How close each function is to the exact result is given in its documentation.

## The stack

Each thread of a program has a stack of **2 MiB**: the main thread, and every thread `std.sync.spawn` starts. `sync.spawn(entry, arg)` takes its context typed, as `std.stack.run` does: `entry` is a `fn(*T) -> u32` and `arg` a `*T`, so a context of the wrong type is a compile error; a `fn(*u8) -> u32` with a `*u8` is `spawn[u8]`. Windows only reserves that much address space; memory backs a page of it when the stack first grows into it, so a larger size costs nothing until a thread uses it. A program that needs more sets it with `stack = "8MiB"` under `[package]`, or `--stack 8MiB` for one file. A size is written in KiB, MiB or GiB (powers of 1024) or in bytes, in whole steps of 64 KiB from 64 KiB to 1 GiB. `sync.spawn_with_stack(entry, arg, bytes)` starts one thread with a stack of its own size.

A library or an object file runs on the threads of the program that uses it, so it cannot set a stack; it is checked against the 1 MiB Windows linkers give unless told otherwise.

The compiler never puts anything large on the stack that the program did not write there. A function whose frame is larger than the stack it will run on is a compile error, since every call to it would end the program; the error names the largest values in the frame. Large data belongs in memory the program allocates itself, `mem.alloc_pages(n)` with `defer mem.free_pages(p)` or an `Arena`, reached through a slice or a pointer. A frame of a quarter of the stack or more is a warning.

Where calls do not recurse, the compiler adds up the frames along each chain of calls, from `main` and from every function nothing calls directly (thread entries, callbacks, tests), and warns where the deepest chain needs more stack than the program's threads have, naming the chain as compiled (a function inlined into its caller is part of the caller's frame); a call through a pointer or into another library adds nothing, and a chain through a function that recurses or through an `snode` is not counted. How deep calls go is decided while the program runs, so no compiler can rule out running out of stack through recursion. A program that does so writes what happened, and on which thread, to standard error, and still ends with `STATUS_STACK_OVERFLOW` (0xC00000FD); it never carries on. Recursion over input of unknown depth should cap its depth, as `std.json` does, or recurse into the smaller part and loop over the rest, as `std.sort` does. A call that needs to go deeper than the thread's stack allows can run on a stack of its own: `stack.run(size, f, ctx)` calls `f(ctx)` on a fresh stack that may grow to `size` bytes, through a Windows fiber on the same thread, run to completion before `run` returns; thread-local variables are the thread's own, `run` may be called inside another `run`, and running out of its stack ends the program in the same way.

## Tooling CLI

`build`, `run`, `test` and `check` take `-` for their file: the source is read from standard input and stands as `stdin.str` in the current folder, where an import with no prefix is then looked for, so a generated program is built without being written to disk (`build -` needs `-o`). The library does the same with `strata::compile_source`, `compile_tests_source` and `check_source`, which take the text and the name it stands under.

- `strata new <name> [--kit]` — Scaffold a program, or with `--kit` a kit, with its `strata.toml`
- `strata build [file.str] [-o out] [--gui | --dll | --obj] [--debug] [--stack size] [-p member]` — Build the project here, or one file; `--stack` sets one file's stack (see *The stack*). A program or DLL gets a `.pdb` beside it, by the program's name and named in its debug directory: its functions, each statement's line, and each function's locals and parameters with their types, which Visual Studio, WinDbg and `dbghelp` read. It is not needed to run the program and stays with whoever built it. A DLL gets a `.lib` too (see *A DLL for other languages*). A `--debug` build keeps named locals in memory, where a debugger can read them, and so runs slower than a release build. A project builds to `build\release` or `build\debug` and is skipped when nothing it was made from has changed
- `strata clean` — Remove the `build` folder of the project or workspace here (a member's own folder in it, in a member), and nothing else; where one of the program's own files is in it, or a `.str` file that no build put there, it says which and removes nothing
- `strata kit install [folder] | pack [folder] [-o out] | list | remove <name> [version]` — Install a kit into your store, pack one with everything it needs, list what is installed, or remove one; with several versions of it there, the version is named
- `strata where` — Show where the toolchain, the kit store and the current project are
- `strata link <a.obj> <b.obj>... [-o out.exe]` — Multi-object AMD64 COFF linker
- `strata run [file.str] [--debug] [--stack size] [-p member] [-- args...]` — Build and run the project here, or one file; arguments after `--` go to the program
- `strata test [file.str] [name] [--debug | --both] [--list] [--json] [--no-cache] [--profile name] [--timeout seconds] [--mutant n] [--stack size] [-p member]` — Run the `test "..."` blocks of every source file in the project here, those of its `tests` folder too, or of one file. A failure is one test's: the test program (`std.testrun`) announces each test as it starts and passes, so when it stops, with a failed `assert`, a crash or a test running past its time limit (`--timeout`, 120 seconds unless given), the test running then has failed and the program starts again at the next; a test running past 10 seconds is reported on standard error while it runs. A test that reaches a module-level `var` of the program, directly or through calls, runs in a process of its own. A project's files build and run in parallel and report in their order; each test's output is shown with it, the failures are listed again at the end, and the run ends `N passed, M failed.` with status 1, or `N test(s) passed.` Results are printed as each test ends. `name` runs only the tests whose name contains it (a lone argument is a file when it ends in `.str`, is `-`, a folder or a manifest, and a name otherwise), and the tests it leaves out are counted (`, K filtered out`). The build is release unless `--debug` is given; `--both` runs release and then `--debug`, naming the build beside each test. `--list` lists the tests instead of running them, with their files in a project; `--json` writes one line of JSON a test, `{"name", "file", "mode", "result", "cached", "time_ms", "output", "failure", "fixtures"}`, with `"reached"`, the points of the code the test reached, when the program records them (`std.testrun.reached`), and one for a file that did not build, and nothing else on standard output. A file's test program is kept, one for each file and build, and built again only when the compiler, the build or a source file it is made from has changed (source from standard input counts as one); a test that passed is not run again while its program and the fixtures it read are unchanged, and is reported `ok (cached)` before the tests that run, and counted (`(N cached)`). Only passes are kept. `--no-cache` builds and runs everything. `--mutant n` tells the test programs which mutant they are (`std.testrun.mutant`, 0 for the program as written), for a tool that builds mutants into one program through a pass over the IR; passes are kept for each mutant apart. `--profile` runs the tests of one of the manifest's profiles, and ends with how many it left out.
- `strata bench [file.str] [name] [--profile name] [--timeout seconds] [--stack size] [-p member]` — Time the `bench "..."` blocks of every source file in the project here, or of one file, built in release and run one at a time: the fastest of 21 runs of at least 2 ms, the middle one, and the change since the last time on this machine, called one only where the middle halves of the two lots of runs do not meet. The times are kept beside the test programs.
- `strata bench <file.str> --runs N` — Micro-benchmark a whole program: compile time, `.text`/`.exe` size, and native runtime
- `strata check [file.str] [--json] [-p member]` — Typecheck & bottom-up visibility verification of the project here, or of one file (with LSP JSON diagnostics), with every constant worked out, used or not, and with its tests: those of the file, or of every file of the project. A build has no tests in it and does not look at them. The first error in the body of each function is told, in the order of the source, since the others need only its signature. An error in a type, a signature or an import ends the check. A constant or an `assert` that needs a function with an error is passed over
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
files = ["theme.css", "sounds"]  # files and folders that go with the program
icon = "art/ridge.ico"            # what Windows shows for the program
description = "A mountain editor" # and says it is

[dependencies]
json = "1.4.0"            # an installed kit, by exact version

[dev-dependencies]
engine = "../engine"      # a kit used from its folder, while neither is released

[test.audio]              # a profile: strata test --profile audio
only = ["src/audio_*", "src/mixer"]   # files and folders; * is any part of a name
under = "100ms"           # that took less when they last ran, or have not run yet
build = "both"            # release, debug or both
timeout = "30s"           # for each test

[rails]
licenses = "MIT OR Apache-2.0 OR BSD-3-Clause"   # the licences accepted in the kits used
```

A manifest is a small part of TOML: sections, text, and lists of text. An unknown section or setting is an error naming its line. A path in a manifest stays inside the manifest's folder.

A **kit** is a package other code imports: every module under its `src` folder, as `kit.<name>.<module>`. A kit comes from one of three places, and its name from only one of them:

- **Shipped** with the toolchain (the `kit` folder beside `std`). Always available, never declared. Its modules are in its folder itself, not in a `src`, and it has a manifest only where it has `files` to list.
- **A member of the same workspace.** Used by the other members as it is on disk, with nothing to install.
- **Installed** in the user's store, `%LOCALAPPDATA%\Strata\kitstore\<name>\<version>` (or the folder named by `STRATA_KITSTORE`). Named in `[dependencies]` with its exact version.
- **A dev dependency**, named in `[dev-dependencies]` by the folder it is in, relative to the manifest and allowed outside it: a game and its engine kept as projects of their own, each used by the other's commands from disk, changes included, with nothing installed. Its own dependencies come along, and its own dev dependencies are relative to its manifest. A package with dev dependencies is neither installed nor packed, a folder on one machine being no release, until each becomes a version in `[dependencies]`.

`std.*` and `kit.*` mean library code and nothing else: they never resolve to a file of the project's own, and the current directory is never searched. The toolchain's folder is found from the compiler program's own location, or named by `STRATA_HOME`.

A version is text, compared for equality and never interpreted. A program has one version of a kit: two kits that need different versions of a third stop the build, and both are named.

**What Windows shows of a program.** `icon` is an `.ico` file of the package, for a program alone, and every picture in it goes into the program. A project's `name`, `version` and `description` go into a version block: the version as it is written, and as the four numbers Windows also wants, which are the numbers its text starts with and 0 for the rest; without a `description` the name stands for it. Every program, a project's or one file's, built by `strata build` or by `strata link`, has a manifest saying that it scales its own windows for the display each is on (per monitor, version 2), that it knows Windows 10 and 11, and that it takes long paths. A `dll` gets its version block and neither of the others. The compiler writes these into a `.rsrc` section itself, and reads no `.rc` files.

**Files beside the program.** `files` in `[package]` lists files and folders of the package, a folder being taken whole. After `strata build` of the project they are beside the program, under the same paths, and so are the files of every kit the program imports a module of, which the kit's own manifest lists: those go in `kit\<name>\` (`kit\<megakit>\<member>\` for a megakit's member). A build copies what differs and takes away what an earlier one put there and is no longer listed; it touches nothing it did not put there, and stops where such a file is in the way of one that is listed. One that is listed and does not exist stops the build before anything is made. The output folder, less the `.pdb`, a DLL's `.lib` and the `.built` record, is what is handed over.

A program finds one with `env.file("theme.css", alloc)`, or a kit's with `env.file("kit/synth/factory", alloc)`: its full path, whatever the current folder is. That is where the file should be, and opening it says whether it is there. `strata run` and `strata test` copy nothing: they tell the program where each package's folder is, and the files are found where they lie. One file built on its own (`strata build src/main.str`) gets nothing put beside it.

**A program's own DLLs.** A DLL that an `extern` names is looked for among the `files` of the package the `extern` is written in, by its name, in the folders listed there too. Found, it is the program's own, and stays in its folder; a kit brings its own the same way, and a program that uses the kit writes nothing. Not found, it is for Windows to find, as `kernel32.dll` is. Two DLLs of one name in a package's `files` are an error, and so is a function or variable that a listed DLL does not have, which `strata check` says too.

```toml
[package]
files = ["dlls"]              # dlls\lua54.dll, and any DLL that one needs
```

```strata
extern "lua54.dll" fn lua_gettop(L: *u8) -> i32
```

The program loads its own DLLs before `main`, each by its full path (`env.file`'s), so that nothing else of that name is picked up; a DLL that one of them needs is found in the same folder, then beside the program, then among Windows' own. Where a function is in the DLL is noted when building and checked when the program starts, and in another version of the DLL it is looked up by its name. A DLL that is not there, or lacks a function the program calls, is named the way a crash is, in a message box too in a windowed program, and the program ends with the code Windows ends one it cannot start with (0xC0000135, or 0xC0000139 for a function). A call then goes through a table, as a call to any DLL does. What a program never calls is not looked for, and a DLL it calls nothing in is not loaded. A library (`--dll`) cannot load a DLL while Windows is loading it, so what it names is left for Windows to find, which looks beside the program and not in a folder there; when a program loads that library as its own, what it needs is found in its folder.

**Object files.** What an `extern "obj"` names is in the object files its package lists in `objects` in `[package]`: `.obj` files, and `.lib`s of them, such as a C compiler makes. `strata build`, `run` and `test` join them into the program or DLL; a kit's come with the kit, and a program that uses it writes nothing. They are packed and installed with a kit, and are not put beside the program. Only those that something in the program wants go in, and those that they want in turn. A name declared and in none of them is an error, which `strata check` says too; a package that lists none leaves `extern "obj"` to `strata build FILE --obj` and `strata link`.

What an object file wants is looked for in the other object files (one marked weak, as `__attribute__((weak))` does, is used where no other file has its own, and one that is only declared so and that no file has is 0); among the few helpers a C compiler counts on (the check of a function's stack and the cookie it goes by, which is another at each start, the probe for a large stack frame, which instructions the processor has, the mark for floating point); in the DLLs that the program's `extern`s name; then in `ucrtbase.dll`, the C runtime that is part of Windows, and in `kernel32.dll`. A DLL's own list of functions is read, so no import library is needed, nor any tool of another language. A name found nowhere is an error that gives the file that wants it. The libraries an object file asks for itself (`/DEFAULTLIB`) are passed over. A C function calls a Strata one by a pointer it is handed.

A `.lib` that only names a DLL's functions is refused. So is an object file with code that is to run before `main`, as C++'s global objects have, since only C's own start-up code runs it: C++ is taken as a DLL. A crash report names an object file's functions, without lines, and so does the `.pdb`. Rails runs such a program in every way but `--exact`.

**A DLL for other languages.** Beside a DLL that exports anything, a build writes its import library, `name.lib`: the DLL's name and those of what it exports, and no code. A C compiler's linker is given it, as is Rust's for `#[link]`; `zig cc` takes the DLL itself, and what loads a DLL when it runs (Python's `ctypes`, C#'s `DllImport`, `LoadLibrary`) needs only that. No header is written: a C caller declares the function.

A **workspace** is a manifest with `[workspace] members = ["app", "kits/shapes"]`. Run in its folder, a command applies to every member, and `-p` picks one. All members build into one `build` folder there.

A **megakit** is a workspace of kits released as one, so that a version names one combination of them that was tested together: its manifest's `[package]` has `kind = "megakit"`, the release's name and version, and the `[dependencies]` every member uses, and its `[workspace]` lists the members. A kit member's modules are `kit.<megakit>.<member>.<module>` (`kit.strata3d.render.mesh`), in the workspace, between members and anywhere else, and by no shorter name; its manifest gives only its name and `kind = "kit"`, its version and outside kits being the megakit's. A megakit has no modules of its own. Its program members are worked on beside its kits and are not released. A member is released only with its megakit, never packed alone. `strata new <name> --megakit` makes one with a member `core`.

`strata kit pack` in a megakit's folder works out, from each kit member's imports, the members and the outside kits it uses, checks each member with only those, and packs the megakit whole with them recorded (`[member-siblings]`, `[member-kits]`), its kit members, and its outside kits in `deps`; it is installed whole, as `<megakit>\<version>` in the store. A program takes it whole, `demo = "1.0"`, or by members, `"demo.render" = "1.0"`, which brings that member, the members it imports and only the outside kits they use. Either way it is one installed version: taking two versions of one megakit, by any members, is the error of two versions of one kit. `strata kit list` shows each megakit's members, with what each brings.

`strata kit pack` writes a package, its manifest, its `src`, the files it lists in `files` and `objects` and those its modules embed from elsewhere in it, with every installed kit it needs in a `deps` folder laid out like the store. `strata kit install` copies into the store whatever it does not hold yet. An installed version is never replaced, and an install that would leave a kit without something it needs copies nothing. Neither command, nor a build, ever runs a project's code.

A project's output is **up to date** when the build request, the compiler, the contents of every source file read and every file embedded, and every place an import was looked for and not found are all as they were. Files are compared by content, not by time.
