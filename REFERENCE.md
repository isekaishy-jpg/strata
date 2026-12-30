# Strata v1.11.0 — Language, Library & Tooling Reference

Factual inventory of what is available in Strata `v1.11.2` (native Windows x86_64 codegen and PE32+ linker). For exact semantics, edge cases, or full API signatures, inspect the compiler source (`src/`), `std/`/`kit/`, or run `strata doc`.

---

## 1. Lexical Elements & Literals

- **Comments**: `// line`, `/* nested block */`, `/// item doc`, `//! module doc`
- **Integers**: decimal (`42`, `1_000`), hex (`0xFF`), binary (`0b1010`), octal (`0o755`), `u64` range literals
- **Floats**: `3.14`, `1e-8`, `2.5e3`
- **A number's type** is the one wanted of it, on either side of an operator (`2.0 * x`, `n + 1`); `i64` or `f64` where none is. So is that of a module-level `let` with no type written (`let RATE = 0.5`, `math.PI`)
- **Strings**: `"..."`, a `str`, or a `[]u8` where one is wanted; followed by a zero byte its length does not count, so its row (`"name".ptr`) is C's text; its bytes are not to be written. Escapes `\n`, `\r`, `\t`, `\\`, `\"`, `\0`, `\xHH`; raw strings `r"..."`, `r#"..."#`
- **Byte character**: `'a'` (`u8`), escapes `\n`, `\r`, `\t`, `\\`, `\'`, `\0`, `\xHH`
- **Booleans & null**: `true`, `false`, `null`
- **Loop labels**: `'label`
- **Keywords**: `up`, `use`, `extern`, `fn`, `type`, `let`, `var`, `threadlocal`, `if`, `else`, `loop`, `in`, `match`, `defer`, `errdefer`, `return`, `break`, `continue`, `try`, `catch`, `ok`, `err`, `as`, `true`, `false`, `null`
- **Contextual**: `snode`, `test`, `interface`, `packed`, `align`, `union`, `distinct`, `win64`, `com`

---

## 2. Types

### Primitives
`void`, `bool`, `i8`, `i16`, `i32`, `i64`, `u8`, `u16`, `u32`, `u64`, `f32`, `f64`, `str` (one text: a type of its own, laid out as a `[]u8`)

### Compound & Pointer Types
| Syntax | Description |
| --- | --- |
| `*T` | Non-null pointer to one `T` (8 bytes); `p.name`, `p.x`, `p[i]`, `p.len` act on the `T`, `p.*` is all of it |
| `^T` | Non-null pointer into a row of `T`s (8 bytes), made by `^a[i]`; `p[i]` is an item, `p[a..b]` a slice, `^p[n]` the row `n` further along |
| `?T` | Optional `T` or `null` (`?*T`, `?^T` and `?fn(...)` are 8-byte null-pointer niches; other `?T` are value + 1-byte tag) |
| `[]T` | Slice `{ ptr: ^T, len: i64 }` (16 bytes); fields `.ptr`, `.len`; `[]` is an empty one where a slice is wanted |
| `[N]T` | Fixed-size array; `N` is a compile-time constant expression; field `.len` |
| `(A, B, ...)` | Tuple; accessed by `.0`, `.1`, ... or taken apart with `let (a, b) = ...` |
| `T ! E` | Error union (`ok(v)` / `err(e)`, or `ok()` for `void ! E`) |
| `fn(A, B) -> R` | Function pointer (non-capturing): a function's name, a method's path (`Point.len`), a generic function with its type arguments (`double[i64]`) or told them by this type; foreign forms: `extern fn(...)`, `extern win64 fn(...)`, `extern com fn(...)`, C variadic `...` |

### User-Defined Types
- **Struct**: `type S = { a: i64 = 0, b: f32 }` (optional field defaults)
  - Layout modifiers: `packed`, `packed(N)`, `align(N)`, `union` (C-style overlay)
  - Bitfields: `flags: u32:3` (width in bits within the field's integer unit)
- **Choice / Tagged Union**:
  - Payload variants: `type Shape = | Empty | Circle(f64) | Rect(f64, f64)`
  - Plain / integer-backed choice: `type Kind: u8 = | A = 0 | B = 1`
  - A variant's text, how it is written outside the program: `| Debug = "debug"`, with its number `| Busy = (16, "busy")`, after what it carries `| Circle(f64) = "circle"`. One given none has its name for one; two of the same text are refused
  - On every choice: `Kind.count`, `k.name() -> str` (as written in the declaration) and `k.text() -> str` (one lookup each), and `k as u8` (its number)
  - On a choice whose variants carry nothing: `loop k in Kind { }` (and `loop i, k in Kind { }`) in the order declared, `Kind.from(n) -> ?Kind`, and `Kind.parse(s) -> ?Kind`, which goes by the texts. A variant or method of the same name the choice declares comes first
  - All of these through a type parameter: `T.count`, `T.from(n)`, `T.parse(s)`, `loop v in T { }`
- **Interface**: `type Reader = interface { fn read(self, buf: []u8) -> i64 }` (16-byte fat pointer `{ data, vtable }`; structural conformance via methods). It is made of an address, `let r: Reader = &file`; and so is one of a smaller interface from a larger, `&rw`, which calls through both
- **Alias**: `type Byte = u8`
- **Distinct**: `type Meters = distinct f64` (same representation, operators and literals as base; distinct for type checking); `type Vec3 = distinct [3]f32` is an array with methods of its own
- **Text, and runs taken as one value**: a slice is a view of a row; a `distinct` type made from one (`type Path = distinct []i64`) is one value: compared and hashed by its contents, a piece `p[a..b]` of the same type, a loop over it giving its items. `str` is the one the language gives, of bytes: `s[i]` is a `u8`, `s.len` counts bytes, and UTF-8 is expected and not checked (`std.utf8` says). It owns nothing: a pointer and a length, as a slice is
  - Neither is taken for the other: `^s[a..b]` and `^s[..]` are the bytes of a text as a `[]u8`, `^s[i]` the row from one of them, and `b as str` says that bytes are a text. The same for any such type: `^p[..]` is the slice, `xs[..] as Path` the value

### Generics
- Type parameters with optional interface bounds: `type Box[T] = ...`, `fn f[T: Writer](x: T)`
- Value parameters (integer or `bool`): `type Ring[T, N: i64] = { data: [N]T }`
- Explicit instantiation: `Vec.new[i64](&mem.heap)`, `Box[i32] { ... }`, and as a value `double[i64]`, `pair[i64, u8]`, `Vec.push[i64]`; or inferred from the expected function type, `let f: fn(i64) -> i64 = double`
- Not needed where the arguments say it, or the place the value goes to: `return Vec.new(&mem.heap)`, `Held { items: Vec.new(a) }`, `let x: f32 = zero()`, `let b: Box[i32] = Box { v: 4 }`. The arguments first, then the place, then a number with no type of its own. A `T` alone is not told by a `?T`, a `T ! E` or an interface, and no later line says it
- A generic function of the program's own that nothing uses has its names looked up; what depends on its types waits for them
- In an expression, `f[A, B]` and `f[*u8]` are type arguments; `f[x]` with one name or value is an index unless `f` is a generic function
- **A branch the type arguments rule out** is left out of that instance: `if K == 4 { return m[3] }` for a `K` of 2, either side of an `if`, statement or value, and the right of `&&` or `||`. The names in it are looked up, its types and indexes are not checked, the same in every build; as the first side of a value it still says the type of a number or a `null` in the other. The condition must name a type parameter and be known when compiling; a function's answer is with its `$` (`if $is_record[T]() { }`). What stands after the `if` is checked for every instance: put it in the `else`.

---

## 3. Declarations & Modules

- **Declaration order**: bottom-up within a module (items see only earlier declarations; mutually recursive functions are grouped in `snode name { ... }`). A type declared further down may be pointed to (`*T`, `^T`, `[]T`, a `fn` that takes one); a value of it, `sizeof`, `==` or a generic instance over it needs the definition first
- **Visibility**: Private to module by default; `up` lifts a declaration one stratum upward to direct importers (`up fn`, `up type`, `up let`, `up var`, `up use ...`).
- **Entry points & DLL exports**: executables require `fn main()` or `fn main() -> <int>` (zero parameters; integer return is the exit code). In `--dll` / `kind = "dll"` builds, every `up fn` in the entry module is exported from the DLL.
- **Imports**: `use a.b`, `use a.b as alias`, `up use a.b.Sym`
- **Globals**: `let NAME: T = expr`, `var NAME: T = expr`, `threadlocal var NAME: T = expr`. A global's first value may hold functions (`let TABLE: [2]fn(i64) -> i64 = [one, two]`, a record with a `fn` or `?fn` field) and strings inside arrays and records (`let NAMES: [3]str = ["alpha", "beta", "gamma"]`); a global that holds a function is called by its name (`hook(1)`, `lib.hook(1)`). A `threadlocal var` cannot start as a function
- **Functions & Methods**:
  - `fn name(a: T) -> R { ... }`
  - Type-associated methods: `fn Type.method(self: *Type, ...) -> R` (callable via `x.method(...)` or `Type.method(&x, ...)`; UFCS also resolves `x.f(...)` to module function `f(x, ...)`, and so for an interface value whose interface has no method `f`; a method `f` of the type's own comes before any such function, and where it is declared further down the call is refused)
  - Foreign calling conventions: `extern fn`, `extern win64 fn`, `extern com fn`
- **Mutual recursion grouping**: `snode group { fn a() ... fn b() ... }`
- **FFI declarations**:
  - `extern "kernel32.dll" [win64|com] fn Name(p: T, ...) -> R`
  - `extern "dll" [conv] { fn ... }`
  - `extern "dll" var Name: T` (or `extern "obj" var ...` for object-file symbols)
  - `extern "obj"` names what is in the object files the package lists in `objects` (`.obj`, and `.lib`s of them): joined into the program, with what they want found in each other, in the DLLs the program names, in `ucrtbase.dll` and in `kernel32.dll`. C, not C++
  - A DLL listed in the package's `files`, or in a folder listed there, is the program's own: loaded from there before `main`, with the DLLs it needs from the same folder. Any other is Windows' to find
- **Tests**: `test "description" { ... }` (executed by `strata test`); `test "description" expects panic("text") { ... }` passes only if it stops the program with a message containing the text, and runs in a process of its own; `test` before another item (`test use std.testing`, `test fn helper()`) makes it part of the file's tests, built only in the file's own test build (see §11); `bench "description" { ... }` holds a loop over `testing.rounds()`, which `strata bench` times (see §11)
- **Compile-time assertions**: `assert(cond)` at module level (evaluated during compilation)

---

## 4. Operators, Statements & Expressions

### Operators
- **Arithmetic**: `+`, `-`, `*`, `/`, `%`, unary `-`
- **Wrapping arithmetic**: `+%`, `-%`, `*%`
- **Bitwise**: `&`, `|`, `^`, `~`, `<<`, `>>`
- **Comparison**: `==`, `!=`, `<`, `<=`, `>`, `>=`. `==` and `!=` also compare records, tuples, arrays and choices, by contents: one of at most eight numbers where it stands, any other by a function the compiler writes for it, one for all types whose values lie alike, and never by reading a description (an overlay or interface inside is refused when compiling); a `str`, or any `distinct` type made from a slice, by its contents, beside a literal of 16 bytes or fewer where it stands. A slice is not compared, nor what holds one: it is a view, and whether its place or its contents is meant it does not say. `b as str` compares bytes, `(&a[0] as *[32]u8).*` a length known when compiling
- **On fixed arrays of numbers**: the arithmetic, wrapping and bitwise operators, also with `=`, element by element on two of one type, or on one and a number (`p + v * dt`); `==` compares whole arrays. `v.x`, `v.zyx`, `v.rgb` pick elements of an array of 2 to 4 numbers by letter (`x y z w` or `r g b a`), and can be assigned to (`v.xy = [1.0, 2.0]`). `std.math`'s functions of one number type take an array an element at a time (`math.sin(v)`, `math.max(v, 0.0)`; `math.is_nan(v)` gives a `[N]bool`). An array of four or more whose bytes are 16 or a multiple of 32 (`[8]f32`, `[4]f64`, `[32]u8`) is worked whole, in one register for each 32 bytes: [docs/math.md](docs/math.md), "Written for speed"
- **Logical**: `&&`, `||`, `!`
- **Assignment**: `=`, `+=`, `-=`, `*=`, `/=`, `%=`, `+%=`, `-%=`, `*%=`, `&=`, `|=`, `^=`, `<<=`, `>>=`
- **Memory & casting**: `&x` (a pointer to one thing), `^a[i]` (a pointer into a row, from item `i`; `i` may be the length), `p.*` (all of what a `*T` points to; not before a dot or brackets, which go through by themselves), `&p[i]` (one item of a row), `&x as ^u8` (one thing as a row of bytes), `x as T` (cast; `v as [3]f64` casts each number of an array), `a[i]` (index), `a[lo..hi]` / `a[lo..]` / `a[..hi]` / `a[..]` (slice)

### Control Flow & Statements
- **Bindings**: `let x = ...`, `var x: T = ...`, and either with any pattern that cannot fail: `let (a, b) = ...`, `let P { x, y, .. } = p`, `var [r, g, b] = pixel`, a choice of one variant. `let` holds for the name, and so does a parameter: `x`, a field of it or an element of it is not assigned. It does not hold for what is reached from it: a pointer, a row or a slice says nothing of whether what it views may change, that of a `let` included. What Strata checks of it: a `--debug` build stops where a `let` or a parameter whose address, row or slice is taken has changed by the end of its scope, naming it; a write to a constant (a literal, a module-level `let`) stops the program in every build, saying so; and a byte of a `str` is not assigned, nor its address taken (`^s[..]` gives the bytes, to write)
- **Conditionals**: `if cond { ... } else if ... { ... } else { ... }`, and `if` expressions
- **A branch gives a value or leaves**: where an `if`, a `match` or a `catch` is used for its value, a branch may end in `return`, `break`, `continue`, `panic(..)` or `unreachable()` instead, with no braces needed after `=>` and `catch`: `err(e) => return err(e)`, `catch |e| return err(LevelErr.BadFile(e))`. If every branch leaves there is no value, which is an error: write it as a statement
- **Loops** (optional `'label:` prefix; `break ['label]`, `continue ['label]`):
  - `loop { ... }` (infinite)
  - `loop cond { ... }` (while)
  - `loop i in start..end { ... }` (the numbers from `start` up to `end` and without it), and `start..=end` (with it). A range counts up: one written backwards, `10..0`, is refused, and one that comes out so as the program runs has no turns. The largest `i64` cannot be counted through
  - `loop x in iterable { ... }` and `loop i, x in iterable { ... }` (slices or any type with `fn next(self: *Self) -> ?T`). `x` is a copy of the item, as it was when the turn began, and is not assigned to; a `--debug` build stops where a method or an address changed it
  - `loop try x in it { ... }` where the iterator's `next` gives `?T ! E`: a failure leaves the function as `try` does, null ends the loop. Without the `try` such a loop is refused
  - `loop &x in xs[..] { ... }` and `loop i, &x in xs[..] { ... }`: `x` points to the item where it lies, so `x.* = 0` and `x.hp -= 1` change it, and the pointer is good after the loop as long as the items are. The items must lie in memory: a slice, not an iterator, a choice or a text
  - Down and in steps: `loop i in iter.down(n, 0)` gives `n - 1` to `0`, `loop i in iter.step(0, n, 4)` one number in four (`std.iter`)
- **Addresses**: the address of a local, or a view of what a `defer` frees, is not returned, nor put where it outlives the block it was made in: `last = &b` and `list.push(&b)` are refused where `b` ends first (SPEC.md, "Addresses, and the block they end with")
- **Pattern matching**: `match expr { pat [if guard] => body, ... }` (statement or expression), the first arm that matches being taken. A pattern is written as the value it matches is, and patterns go inside patterns to any depth:

  | Matches | Pattern |
  |---|---|
  | anything | `_`, which here and everywhere is no name and cannot be read, or a name in lower case, which binds a copy that is not assigned to |
  | a number, a character, a `bool`, a text | `3`, `'a'`, `true`, `"abc"` |
  | a number or a character in a span, both ends included | `1..=5`, `'a'..='z'` |
  | a constant | its name, `SPACE`, `keys.SPACE` |
  | what is equal to a variable, or to a constant in lower case | the name in backticks, `` `wanted` `` |
  | a variant | `Circle(r)`, `Quit`, `Shape.Quit` |
  | `?T`; `T ! E` | `null`, or the pattern of the value; `ok(v)`, `ok()`, `err(e)` |
  | a tuple; a record | `(a, 0)`; `P { x: 0, y, .. }`, where `y` is `y: y` and `..` stands for the fields not named |
  | an array or a slice | `[a, b]`, `[first, ..rest]`, `[.., last]`: one rest, `..` or `..name`, which binds a slice, or a `str` of a `str` |
  | a row | `['0', 'x', ..]`, `[a, ^rest]`: it ends in a rest, having no length |
  | the start or the end of a text | `"GET " ..path`, `"#" ..`, `"POST " ^row`; `..stem ".str"` |
  | a part, to change it where it lies | `&name`, a pointer to it |
  | any of several | `A \| B`, each binding the same names |

  - A capitalised name is a variant or a constant, or an error. A bare name in lower case that is also a constant in sight, or a variant of what is matched, is an error too: write it in backticks to compare, or choose another name to bind.
  - A `match` on a pointer, or a pattern where a pointer lies, matches what it points at; a bare name binds the pointer.
  - Floats are no patterns, and a comparison other than being equal is a guard's: `n if n > 3 => ...`. One guard to an arm, after all its alternatives. A guard may not change what is matched: a `--debug` build stops where one did.
  - Every value is covered or the build fails, but that a statement may leave out numbers and `bool`s; what is compared when the program runs, and an arm with a guard, covers nothing. An arm that can never run is refused.
- **Deferred cleanup**: `defer stmt`, `errdefer stmt` (runs only on error return)
- **Error handling (`T ! E`)**: `ok(v)`, `ok()`, `err(e)`, `try expr` (propagates error; disallowed inside `defer`), `expr catch [|e|] { ... }`, whose last line is the value (an `if` or a `match` too), and `expr catch null` where a `?T` is wanted, for any `T`; a failure that is never looked at is a compile error, as the result of a call, in a name never used (`_x` too) and inside a tuple or a record; only `_ = expr` ignores one
- **Optional narrowing (`?T`)**: flow-sensitive narrowing via `x != null` / `x == null` checks (including early-return guards) for non-address-taken variables and module-level `let`s (`X`, `module.X`), plus `match`; a field or a module-level `var` is copied to a local first
- **Escape checking**: compile-time check preventing pointers, views, or collections referencing local storage or local-owned allocations from escaping via returns, globals, or out-parameters
- **Literals**: struct `S { a: 1 }`, a field given a value of its own name written once, `S { a, b: 2 }`, array `[1, 2, 3]`, array repeat `[0; N]`, tuple `(a, b)`, anonymous non-capturing function `fn(x: i64) -> i64 { return x }`
- **Crashes**: a program that crashes writes the system's code, what it means, the address and the calls that led there (`main.deep +0x1e7b`), and ends with the system's code; `panic` writes its message and the same calls and ends with 1; a `gui` program shows it in a message box too. Every program and DLL gets a `.pdb`, which turns a place into a file and line
- **Debug builds (`--debug`)**: enables runtime checks (slice/array bounds, integer arithmetic/negation/division overflow, shift-amount range, optional/null checks, a `let` or a parameter changed through a view of it, misaligned integer-to-pointer casts, a `match` that no arm fits, as a choice whose tag names none of its variants does, or a value with one in it, and in `mem.heap` double frees, wrong-size frees and writes after a free, with fresh blocks `0xCD` and freed ones `0xDD`), with `debug_build() == true`; every stop writes the stack (`std.trace`)

---

## 5. Compile-Time Evaluation & Reflection

### Compile-Time Evaluation (`comptime`)
- **Evaluated at compile time**: module-level `let` initializers, array lengths (`[N]T`), array repeat counts (`[v; N]`), value generic arguments, reflection field indices, module-level `assert(cond)`, and what `$` marks.
- **`$` fixes a value where it is used**: `$names_of[T]()` and `$(a + b)` are worked out when compiling and kept in read-only memory, as a module-level `let` with that initializer is, one for each set of type arguments; the build fails if that cannot be done. `$` marks the first call after it, so `$table()[i]` indexes the fixed table and `$f().g()` is refused: `$(f().g())` or `($f()).g()`. A local variable cannot be read.
- **Worked out only if used**: a build works out a module-level `let` or a `$` only when the program it makes uses it; `strata check` and `strata test` work out every one, so one that fails is found though nothing uses it. A result that takes over 500,000 steps is kept for later builds, under the contents of the files its code is in (SPEC.md, "Constants").
- **Capabilities**: runs an IR interpreter with `--debug` checks always active; supports locals, structs, arrays, slices, pointers into values, loops, recursion, and interface calls.
- **Restrictions**: cannot call `extern` functions, access module-level `var`, run effectful intrinsics, or return stack addresses; per-constant limits are `100,000,000` IR steps, call depth `1,000`, and `256 MiB` memory.

### Reflection (`type_info` & `std.reflect`)
- **Compile-time queries**: `sizeof(T)`, `alignof(T)`, `offsetof(S, field)`, `type_info(T) -> *reflect.TypeInfo` (read-only static metadata): a type's name is `type_info(T).name`, its fields `type_info(T).fields`, each with `name`, `offset` and `info.size` (`type_name` and the `field_*` queries were retired for these).
- **Numbers as text (`std.num`)**: `num.format_f64(x, out)` and `num.format_f32(x, out)` write the shortest text that reads back as `x` into `out` (`num.FORMAT_MAX` bytes), giving the text written, a `str` in `out`: decimals from 10^-5 to 10^16, whole numbers above in full, `1.5e-7` below, `nan`, `inf`, `-inf`, `-0`; `{}` writes floats so. `num.format_int(n, out)` does the same for an integer. `num.parse_f64(s)`, `num.parse_f32(s)` read a float exactly, the nearest, ties to even (Clinger's fast path, Eisel and Lemire's method, an exact comparison past 19 digits): a sign, digits with `_` between two, `.`, an exponent, or `nan`, `inf`. `num.parse_int[T](s)` reads an integer of any type `T`, in base 10 or after `0x`, `0b`, `0o`, with `_` between digits; `OutOfRange` when `T` cannot hold it. `num.parse_int_base[T](s, base)` takes a sign and digits of that base and nothing else, for a file format or a protocol. `parse_f64_prefix`, `parse_f32_prefix` and `parse_int_prefix[T]` read from the start of a longer text and give the value and how many bytes it took. Errors: `NumErr.Empty`, `Invalid`, `OutOfRange`.
- **Integers and collections (M348)**: `u128.I128`, signed, beside `U128` with the same methods (and `neg`, `is_negative`, `mul_i64`; `divmod` rounds toward zero, the remainder taking the dividend's sign). `math.checked_add[T]`, `checked_sub[T]`, `checked_mul[T]`, `checked_neg[T]` for any integer type `T` give `?T`, null when the exact result does not fit. `Vec`'s `extend`, `insert`, `remove`, `swap_remove`, `truncate`, `resize`, `retain` and `last`. `sort.stable[T](s, cmp, alloc)` keeps equals in their order, with a buffer from `alloc`; `sort.sort` needs none and does not. `sort_with` and `stable_with` also hand the order a value of yours, and `select_nth` puts only the `n`th in its place. `str.is_digit`, `is_alpha`, `is_alnum`, `is_space`, `is_hex`, `is_ident_start`, `is_ident` (ASCII); `str.last_index_of`; `str.strip_prefix` and `strip_suffix` give `?str`; `str.eq_ignore_case` compares ASCII text without regard to case.
- **Files and Windows text (M349)**: `fs.full_path(path, arena)` gives a path from the drive, `.` and `..` worked out (the file need not exist); `fs.modified(path)` gives when a file or folder was last written, in nanoseconds since 1970. `utf8.to_utf16(s, alloc)`, `utf8.from_utf16(w, alloc)` and `utf8.utf16_len(s)` convert exactly, both ways, refusing text that is not UTF-8 and a surrogate alone (`utf8.wide_temp` and `utf8.from_wide`, for the Windows `W` calls, lose nothing).
- **Buffered output and the speed of `std` (M350)**: `io.BufferedWriter.new(inner, buf)` is a `Writer` over another that holds what is written in `buf` (a slice the program gives, which must outlive it) and passes it on when `buf` is full or when the program calls `flush`; what is as long as `buf` goes straight through. A writer that takes less than it is given is asked again; once anything has not got through, it takes no more and every `flush() -> void ! io.IoErr` fails, for good. Nothing is flushed behind the program's back, and what is held when it stops is lost: `try out.flush()` before saying that it is written. `==` on two texts compares eight bytes a word, `mem.copy_bytes` copies in 64-byte blocks, `utf8.is_valid` passes over plain ASCII eight bytes at a time.
- **Bytes and writers (M402)**: what a file, a socket, a pipe or a child process carries is `[]u8`: `fs.write_file(path, data)`, `append_file`, `fs.read_file(path, arena) -> []u8`, `Socket.send`, `Socket.recv(buf) -> []u8`, `UdpSocket.recv_from(buf)`, `Pipe.read(buf)`, `Child.write_input`. A literal is given to one as it is, a `str` as `^s[..]`, and `fs.read_text(path, arena)` reads a file as text. `io.Writer`'s one method is `write_some(self, b: []u8) -> i64`, which writes what it can and says how many bytes that was; `w.write_str(s)` works on any `Writer`. `crc32`, `fnv1a_64`, `xxhash64`, `murmur3_128` and `siphash24` in `std.hash` each take a `[]u8`; `utf8.is_valid(b)` takes one, being what is asked before `b as str`. `heap.Heap.new(alloc, cmp)` takes the comparator `std.sort` takes: `cmp.compare` puts the smallest on top.
- **Searching and ordering text and bytes (M403)**: `std.bytes` has `find_byte`, `count_byte`, `starts_with`, `ends_with`, `index_of`, `last_index_of`, `contains` and `compare` over `[]u8`, and `std.str` the same over text. `bytes.eq_constant_time` takes as long whatever the bytes are, for keys and codes. `str.compare(a, b)` orders by bytes, negative, 0 or positive as `std.sort` takes, so `sort.sort(names, str.compare)`; 0 exactly where `a == b`; text has no `<`. `str.compare_ignore_case` folds the letters of ASCII and nothing else, 0 exactly where `eq_ignore_case` holds. Whether two rows hold the same bytes is `a as str == b as str`.
- **Numbers and records in bytes (M403)**: `bin.at[T](b, i) -> ?T` copies out the `T` that begins at byte `i`, `bin.view[T](b, i) -> ?*T` sees it where it is, and `bin.view_many[T](b, i, n) -> ?[]T` sees `n` of them; each null where the bytes are too few, in the machine's own byte order.
- **Text to Windows and to C (M403)**: Windows' `W` calls take `utf8.wide_temp(s)`, and what they give is read with `utf8.from_wide(w, n, alloc)` or `utf8.from_wide_into`; a file's name comes back the same whatever is in it. C's text is a `^u8` that ends at a zero: `str.c_len(p)`, `str.from_c(p)` (a view), `str.c_temp(s)` (a copy in the thread's temporary memory, null if `s` holds a zero); a literal's own row, `"name".ptr`, is one already.
- **Networking (M357)**: `net.dial(host, port, limit_ms)` looks a name up and connects, trying its addresses side by side, IPv6 and IPv4 in turn, 250 ms apart, and keeps the first that answers; `net.connect(addr, limit_ms)` connects to one address. `net.listen(addr, backlog)` listens on `any_v4(port)`, `any_v6(port)` (IPv4 too), `loopback_v4(port)` or `loopback_v6(port)`; port 0 is any free one, and `local_addr` says which. An `Addr` is an IPv4 or IPv6 address and a port, read by `net.parse_addr("[::1]:80")` and written by `write_to`; `resolve(host, port, arena)` gives all of a name's. On a `Socket`: `send_all`, `recv(buf)` (empty once the other end has closed), `recv_within(buf, limit_ms)` (null when nothing came, the socket good to use still), `set_nodelay`, `shutdown_send`, `peer_addr`; `&socket` is an `io.Writer` and an `io.Reader`, `socket.failure` saying why one failed. UDP is `net.bind(addr)`, `send_to(data, addr)`, `recv_from`, `recv_within` and `set_broadcast`. `net.poll(watches, limit_ms)` waits on many sockets at once, each a `socket.watch(read, write)` asked afterwards whether it is `readable`, `writable` or `ended`. `NetErr` tells `NotFound`, `Refused`, `TimedOut`, `Reset`, `Unreachable` and `AddrInUse` apart. A limit below 0 is 0. Winsock is started by the first call; `init` and `cleanup` may still be called.
- **Files read and written in parts (M358)**: `fs.open(path, how) -> File ! FsErr`, `how` being `Open.Read`, `Write` (made, or emptied), `Append` (made if it is not there, every write at the end), `Update` (read and written, its contents kept) or `CreateNew` (`AlreadyExists` if it is there). A `File` has `read(buf)` (how many bytes, 0 at the end), `write(data)` (all of it or an error), `read_at(buf, at)` and `write_at(data, at)`, `seek(offset, Seek.Start)` (or `Current`, or `End`), `position`, `size`, `set_size`, `sync` and `close`, and other programs may read, write, rename and delete it meanwhile. The functions for whole files, such as `fs.read_file`, do not take a file that another is writing. `FsErr` tells `NotFound`, `AlreadyExists`, `Denied` and `Busy` (another program has it open: trying again may help) apart. `fs.read_dir(path, alloc)` gives a folder's entries one at a time, `loop try e in it { }`: a folder that cannot be read to its end is a failure, not a shorter list. `fs.remove_file`, `mkdir` and `rmdir` give `void ! FsErr`: `mkdir` of what is there is `AlreadyExists`, and a program that does not mind writes `_ = fs.remove_file(p)`. `fs.info(path)` tells size, times and kind at once, `fs.read_lines` gives a file's lines, `symlink` and `read_link` make and read a link, and `temp_file` and `temp_folder` make one with a name of its own.
- **Readers (M358)**: `io.Reader` is any type with `read_some(self, buf: []u8) -> i64 ! io.IoErr`: how many bytes it gave, 0 at the end; the reader itself keeps why it failed. A `File`, a `Socket`, a `Pipe` and `io.stdin` are readers. `io.BufferedReader.new(&file, buf)` gives any reader's lines with `read_line(arena) -> ?str ! io.IoErr`, null at the end, and is a reader itself, with `read_exact`; `io.Bytes` reads from bytes in memory, and `io.copy(from, to, buf)` hands one on to a writer. A line whose end could not be read is not a line, and after a failure there are no more.
- **Messages over a stream (M359)**: `kit.net.frame`: `frame.write(&out, message)` sends a message with its length before it through an `io.BufferedWriter`, and `frame.Messages.new(&reader, buf)` gives them back whole with `next()`, however the bytes arrived; `buf`'s length is the longest message it takes.
- **The system's services (M360)**: `rand.fill_secure(buf)` and `rand.secure_u64()` give random bytes from Windows, fit for keys and identifiers, and `Rng.from_os()` a generator seeded from them. `time.sleep_until(deadline_ns)` and `time.sleep_ns(ns)` sleep on a high-resolution timer, and so does `time.sleep_ms`, some tenths of a millisecond late where `Sleep` was up to two 15.6 ms ticks; `sleep_ms(0)` lets another thread go first. `sync.RwLock` is held by many to read (`lock_read`, `try_lock_read`, `unlock_read`) or by one to write (`lock`, `try_lock`, `unlock`), never twice by one thread. `sync.Once` sets something up once: `begin()` is true for the one thread that does it, which then calls `finish()`, or `fail()` for the next to try. After `sys.watch_interrupts()` the first Ctrl-C or Ctrl-Break, and the console closing, are told to the program by `sys.interrupted()` and `sys.wait_interrupt_within(limit_ms)`; a second Ctrl-C ends it, and `sys.interrupt_handled()` lets a closing console go. `env.home_dir`, `config_dir`, `cache_dir` and `saved_games_dir` give the user's folders. `env.file(name, alloc)` gives the full path of a file that goes with the program (`files`, §9), a kit's as `kit/<name>/...`, wherever the program was built or is run from.
- **Text and slices (M361)**: `str.join(parts, sep, alloc)` and `str.repeat(s, n, alloc)`. For a slice of any type whose elements `==` compares, `std.algo` has `contains`, `index_of`, `eq`, `fill`, `dedup` (one of each run of equal elements, moved to the front, and how many) and `rotate_left`. In sorted items, `algo.lower_bound(items, key, cmp)` is where `key` goes before its equals, `upper_bound` after them, and `binary_search` the first equal to it or null; the key may be of another type than the items (`algo.lower_bound(marks, byte, fn(m: Mark, at: i64) -> i64 { return m.byte - at })`). They take as many steps whatever the key, and no jump to guess, so they are the ones to use over a loop written by hand (M443).
- **A steady game loop (M362)**: `kit.time.pace`: `Pace.new(rate, frame_rate)`; each time round, `begin()` gives how many steps of the simulation to take, `blend()` how far to draw between the last two, and `wait()` sleeps until the next frame's time. `max_steps` limits what a slow frame may take, `dropped` counts what it left, and `times()` gives the slowest, the average and the spread of the last 128 frames.
- **Processes and standard input and output (M351)**: `proc.Command { args, dir, env, stdin, stdout, stderr }` runs a program given as a list of arguments (the program first), each quoted for Windows by the rules `env.args` reads back, so a space, tab, quote or backslash in one arrives whole (`proc.command_line(args, alloc)` gives the quoted line; a program name holding a quote, a NUL anywhere, or text that is not UTF-8 is `ProcErr.BadCommand`, and for a batch file, whose arguments `cmd.exe` reads by rules of its own, so is an argument holding a quote, a `%` or a line's end, or a `%` in the file's name). `dir` is the child's working directory; `env` changes this process's environment for it (`NAME=value` sets, `NAME` alone takes away, the rest passed on). Each stream is `Stdio.Inherit`, `Pipe` or `Discard`. `c.spawn()` gives a `Child` with `write_input`, `close_input`, `read_output` and `read_errors` on its pipes (a pipe read to its end is given back), `kill()` (the child and every process it started, through a job; exit code 1), `wait_within(ms)` (null while it runs) and `wait()`. `c.run()` gives its exit code; `c.capture(input, limit_ms, arena)` feeds it `input` and collects standard output and standard error apart into an `Output { exit_code, stdout, stderr, timed_out }`, both `[]u8` (`o.stdout as str` where the program writes text), killing it past `limit_ms` (none when 0); output is read until every process holding it has closed it. `proc.spawn`, `run` and `capture` taking one command line stay, passing it as it is. `io.read(buf)`, `io.read_all(arena)` and `io.read_exact(n, arena)` (null when input ends first), which give bytes, and `io.read_line(arena)`, which gives text (without `\n` or `\r\n`; null at the end), read standard input through one buffer, so they mix; one thread reads at a time. `io.stdout` and `io.stderr` are `Writer`s (`io.Stream`), for `io.BufferedWriter` and `fmt`. `println` and `eprintln` write the line and its end in one call, so threads printing at once do not split each other's lines.
- **Math**: [docs/math.md](docs/math.md) is the one document on it: what the numbers promise (the same bits on every machine and in every build), every function of `std.math`, `std.bits` and `std.vmath` with its accuracy, vectors, comparisons of arrays, matrices, and the processors a program runs on. `python -I tools/math_ulp.py --strata <compiler>` measures the functions, and `python -I tools/mend_math.py <files or folders>` mends a program written for the names before Strata v1.8.5.
- **What the December 2026 review added and changed in `std`**:
  - `Vec`: `with_capacity(alloc, n)`, `get(at)` (a `?T`, null outside the length: the read by position every build checks, where `v.ptr[at]` is a bare pointer none does), `is_empty()`, `capacity()`. `remove(at)` and `swap_remove(at)` give the item and stop the program on a position outside the Vec, as a failed `assert` does; a `remove` by key or handle (`StrMap`, `HashMap`, `Pool`) gives `?T`, and a set's a `bool`.
  - `BitSet`: `difference_with`, `is_empty`, `items()` (its set bits, ascending). `mem.room_pow2(n, least)`: the power of two a table grows to, stopping past 2^62.
  - Numbers as text: `io.write_f64` and `{:.N}` write the exact decimal value rounded to `N` places, ties to even; a negative value that rounds to zero keeps its sign (`-0.00`).
  - A function whose last two parameters are `f: str, args: []fmt.Arg` is called as `fmt.print` is, with a format the compiler checks against the values; it hands both on with `fmt.write(w, f, args)`. So handed on, or given a `[]fmt.Arg` made elsewhere, a format is not checked again: one with a place that has no value left stops the program.
  - `log.Logger.to(out, min_level, use_color)` writes to any `io.Writer`; `Logger.new` writes to standard output. An entry takes a format, `log.info("net", "{} in {} ms", n, ms)`, is one write, and costs a test where its level is off.
  - `date`: `format_iso8601` writes `.mmm` when the time has milliseconds, `parse_iso8601` reads a fraction of a second of any length, and there are `DateTime.to_unix_millis()` and `from_unix_millis(ms)`.
  - `fs`: `DirEntry.is_link` and `WalkEntry.is_link`; `rmdir_all` removes read-only files too, and does not follow a link out of the folder.
  - Windows text: `std.pipe`, `std.reg`, `std.clip` and `sys.hostname` use the `W` calls, so their text is UTF-8 both ways. `std.win32` no longer declares the `A` forms `std` does not use (`CreateFileA`, `DeleteFileA`, `GetFileAttributesA`, `CreateDirectoryA`, `RemoveDirectoryA`, `FindFirstFileA`, `FindNextFileA`, `LoadLibraryA`, `GetCommandLineA`, `GetCurrentDirectoryA`, `MessageBoxA`); `std.windows` has every one.
  - `iocp.Completion.error`: the Windows error of a completion that failed. `proc`: a child is handed only the handles meant for it.
- **Equality and hashing**: `hash.of(&a)`, in `std.hash`, hashes a value of any type `==` compares, and `hash.keyed(k0, k1, &a)` hashes one under a key, by SipHash-1-3, for keys sent from outside. The compiler writes both for the type, as it writes `==`, so neither reads a description; values that are equal hash alike. The top bits of `hash.of` are the good ones: a table of `1 << k` places takes `h >> (64 - k)`. A NaN equals nothing, itself included (as IEEE 754 has it, and Go): a record holding one is not `==` to itself, and a key holding one is never found again in a `HashMap`, where each insert of it adds an entry. A `--debug` build refuses such a key.
- **Maps and sets (M412, M413)**, in `std.map` and `std.set`, of any key `==` compares. Each says beside its declaration what it is good at and what it promises.
  - `HashMap[K, V]` is the one to reach for. Its entries stand in a row in the order they were put, and `entries()` is that row, a `[]Entry[K, V]` of `key` and `value`: `loop e in m.entries()` walks it, and a value may be written through it (`row[i].value += 1`). `new(alloc)` makes one and allocates nothing; `insert` gives the value replaced or null; `get`, `get_ptr` (to change a value in place), `get_or_insert(key, value)` (`m.get_or_insert(word, 0).* += 1` counts), `contains`, `index_of` (a key's place in `entries()`), `remove` (the last entry moves into the place of the one taken out), `remove_in_order` (the rest keep their order, at the cost of the entries after it), `retain(keep)`, `sort(cmp)`, `extend(entries)`, `eq` (whether two maps hold the same, in whatever order), `len`, `is_empty`, `clear`, `free`; and for room `with_capacity(alloc, n)`, `capacity`, `reserve(more)`, and `try_reserve(more)`, which gives `mem.AllocError` where the others stop the program..
  - Its hash is keyed by numbers taken at random once a run, so keys from outside cannot be made to collide; the order of its entries does not depend on it. `HashMap.new_fast(alloc)` hashes with one multiply instead, for a map of numbers run hot, and turns keyed by itself if its searches grow long.
  - `StrMap[V]` is one from text that keeps copies of its keys, in blocks; `HashMap[str, V]` holds a key as a view, which must stay as it is while it is in the map. Its `with_capacity`, `reserve` and `try_reserve` take the bytes of the keys too.
  - `LinearMap[K, V]` (finding keys that are there, in a table too large for the caches) and `SwissMap[K, V]` (keys often absent, and putting) have the same functions over other tables. Their order means nothing, so they have no `index_of`, `remove_in_order` or `sort`, and `entries()` is a walk (`loop e in m.entries()`).
  - `HashSet[K]` and `StrSet` are a `HashMap` and a `StrMap` to nothing: `insert` and `remove` say whether the set changed, `items()` is its keys as a slice, and `union_with`, `intersect_with`, `difference_with` and `is_subset` take another set. The rest is the map's.
  - `BTreeMap[K, V]` and `BTreeSet[K]` keep their keys sorted, in the order a function gives: `BTreeMap.new[str, i64](alloc, str.compare)`, `cmp.compare` for numbers. `first()` and `last()` are the least and the greatest entry (or key), `entries()` (`items()`) walks them in order, and `range(from, to)` from one key to before another, `null` for either being that end: `loop e in m.range("b", null)`. The rest is a `HashMap`'s, but for what gives a place or an order (`index_of`, `remove_in_order`, `sort`). Finding a key costs several times a hash map's.
  - A name for each different text, as a compiler keeps its identifiers: `names.get_or_insert(s, names.len() as u32).*` on a `StrMap[u32]`, and `names.entries()[n].key` gives the text back.
  - A view (`entries()`, `items()`, a pointer from `get_ptr` or `get_or_insert`) ends when a key is put or taken out. A key changed where it stands is found when a table next grows, sorts or loses a key in a `--debug` build, which also stops two threads that use one map at once.
- **`std.reflect` descriptors**:
  - `Kind`: `Void`, `Bool`, `Int`, `Uint`, `Float`, `Pointer`, `Row` (a `^T`), `Optional`, `Slice`, `Array`, `Record`, `Tuple`, `Overlay`, `Choice`, `ErrorUnion`, `Interface`, `Function`
  - `TypeInfo`: `kind`, `name`, `base: ?*TypeInfo`, `size`, `align`, `fields: []Field`, `variants: []Variant`, `elem: ?*TypeInfo`, `len`, `tag_size`, `tag_signed`, `flag_at`; and, for a choice whose numbers have gaps, `least_tag` and `places: []u16`, a table that finds a variant by its number
  - `Field`: `name`, `offset`, `info`, `bit_offset`, `bit_width`; `Variant`: `name`, `tag`, `fields`
  - A distinct type is described as itself (`type_info(Meters).name` is `Meters`, `type_info(str).name` is `str`), as its base is in everything else, with `base` its base's description; `base` is null for any other type.
  - A description is for a value whose type is not known where the code is written, which is printing. What the language does with a value of a type it knows never reads one: `==`, `hash.of`, `match`, `v.name()`, `v.text()`, `T.from`, `T.parse`, `T.count` and `loop v in T` are written out for the type or are one lookup in a table.
- **`type_info` needs no import**: the compiler loads `std.reflect` for a module that calls it, knowing it by its place in `std`; `use std.reflect` names its types. Descriptions are read when compiling too, in constants and module `assert`s (`let N: i64 = type_info(P).fields.len`); a constant cannot keep a description's address, which is compile-time memory's.
- **Text and bytes**: `Any.text` gives the text of a `str` or of a type made from one. A `[]u8` is a slice of numbers, and is written as them (`[1, 255, 72]`); `b as str` says that bytes are a text.
- **Dynamic value inspection (`Any`)**: `reflect.of(&x) -> Any`, `Any.field`, `Any.len`, `Any.element`, `Any.target`, `Any.variant`, `Any.int`, `Any.float`, `Any.bool`, `Any.text`, `reflect.bit_field`. `std.reflect` imports nothing, so any module can read a description. A value is filled in through one too, as `std.json` does: `Any.set_int`, `set_uint`, `set_float`, `set_bool`, `set_text`, `set_slice`, `set_null`, `set_variant`, `fill` (a `?T` made to hold a value), `has_default` and `start` (a field's default), and `reflect.field_named` and `TypeInfo.variant_named`.
- **Writing values (`std.fmt`)**: `fmt.write_any(w, a)` writes any value as Strata would write it, text quoted with its control bytes and what is not UTF-8 escaped (`\n`, `\r`, `\t`, `\0`, `\xHH`).

---

## 6. Built-ins & Compiler Intrinsics

### Global Built-ins
| Built-in | Signature / Form | Description |
| --- | --- | --- |
| `sizeof(T)` | `-> i64` | Size of type `T` in bytes |
| `alignof(T)` | `-> i64` | Alignment of type `T` in bytes |
| `offsetof(S, field)` | `-> i64` | Byte offset of `field` in struct `S` |
| `type_info(T)` | `-> *reflect.TypeInfo` | Read-only compile-time type descriptor |
| `embed("path")` | `str`, or `[]u8` where that is wanted | A file's contents, as if written there as a literal. The path is written out, from the source file's folder, and stays inside the package (the folder of the nearest `strata.toml`; with none, the program's). Read-only, once in the program however often it is embedded, at a multiple of 16; usable when compiling |
| `debug_build()` | `-> bool` | `true` under `--debug`, constant-folded to `false` otherwise |
| `assert(cond)`, `assert(cond, "fmt {}", args...)` | `void` | Runtime check in functions (a failure shows the condition, the values it compared and the message); compile-time check at module level |
| `panic(msg)` | `void` | Abort with message, file, and line |
| `unreachable()` | `void` | Abort with file and line if reached |

### Compiler-Backed `std` Built-ins
- **`std.fmt`**: `fmt.print`, `fmt.println`, `fmt.write(writer, ...)`, `fmt.format(alloc, ...)` — compile-time checked format strings, as for any function that ends in `f: str, args: []fmt.Arg`: `{}` and `{:[[fill]align][+][0][width][.precision][x|X|b|o|e]}` (`<`, `>`, `^`; the fill is any one character; `+` writes the sign of a number not below zero too; `e` a float with a power of ten, `1.5e3`; `{{` / `}}` escapes)
- **`std.bits`**: `bits.shl`, `bits.shr`, `bits.rotl`, `bits.rotr`; `bits.mul_high`, `bits.mul_high_signed` (the high half of a 128-bit product) and `bits.swap_bytes`, each one instruction. `math.mul_wide` gives a product's two halves and `math.div_wide` the quotient and remainder of 128 bits by 64
- **`std.atomic`**: `load`, `store`, `exchange`, `compare_exchange`, `fetch_add`, `fetch_sub`, `fetch_and`, `fetch_or`, `fetch_xor`, `fence`, `spin_hint`
- **`std.cpu`**: `cpuid_into`, `xcr0`, `cycles` (`rdtsc`), `prefetch` (`prefetcht0`); on blocks of `[16]u8`, the steps of AES `aesenc`, `aesenclast`, `aesdec`, `aesdeclast` and `aesimc`, and the product with no carry `clmul_low`, `clmul_high` and `clmul_cross` (`pclmulqdq`)

### The Processor a Program Needs
- Every program needs the x86-64-v3 instructions (AVX2, FMA, BMI1/2, LZCNT, MOVBE, F16C and those beneath them) and a system that keeps their registers. It asks before `main`: without them it writes what is missing to standard error (a `--gui` program shows it in a message box) and exits with 216. A DLL does not load (`ERROR_DLL_INIT_FAILED`). `--obj` code linked by another linker does not ask by itself: `cpu.can_run()` asks, called before any other Strata function.
- AES-NI and PCLMULQDQ are not of that level. A program that uses the functions of `std.cpu` for them, and no other, asks for them too, in the same way; `cpu.can_run()` does not (`cpu.features().aes` and `.pclmul` say).

---

## 7. Standard Library (`std`)

| Category | Modules |
| --- | --- |
| **Memory & Allocation** | `std.mem` (`Allocator` interface, `create`/`destroy` for one thing (`*T`), `alloc_array`/`free_array` for a row (`^T`), `unfilled[T]()` for room nobody has filled, `HeapAllocator`/`mem.heap`, `PageAllocator`, `Arena`, `LocalAllocator`, `CoTaskAllocator`), `std.mmap`, `std.stack` (custom stack execution) |
| **Collections** | `std.vec` (`Vec[T]`), `std.map` (`HashMap[K, V]`, `StrMap[V]`, `LinearMap[K, V]`, `SwissMap[K, V]`, `BTreeMap[K, V]`), `std.set` (`HashSet[K]`, `StrSet`, `BTreeSet[K]`), `std.deque` (`Deque[T]`), `std.heap` (`Heap[T]`), `std.ring` (`RingBuf[T]`), `std.pool` (generational `Pool[T]`), `std.chain` (`Chain`, a list through a pool's records), `std.bitset` (`BitSet`), `std.flags` (`Flags[T]`, a set of a choice's variants), `std.buf` (`ByteBuf`) |
| **Algorithms & Iteration** | `std.iter` (`Iterator[T]`; `down(a, b)` for the numbers of `b..a` from the last, `step(a, b, by)` for one in every `by`), `std.algo`, `std.sort`, `std.cmp` (`lt`, `eq`, `compare`, ... as functions), `std.hash` (`of` and `keyed` for a value of any type; FNV-1a, CRC32, xxHash of 64 and of 32 bits, MurmurHash3, SipHash), `std.sha2` (SHA-256, SHA-384, SHA-512), `std.hmac` (HMAC, PBKDF2), `std.rand` (SplitMix64, XorShift64*, shuffle, random bytes from Windows) |
| **Strings, Formatting & Parsing** | `std.str`, `std.bytes`, `std.utf8`, `std.fmt` (`StringBuilder`, checked formatting), `std.cli`, `std.path`, `std.log`, `std.regex`, `std.json`, `std.hex`, `std.base64`, `std.url`, `std.uuid` |
| **Binary & Numerics** | `std.num` (numbers as text and back), `std.bin` (LE/BE reader/writer), `std.bitstream`, `std.bits`, `std.math`, `std.special` (`erf`, `gamma`, the normal distribution), `std.complex`, `std.u128`, `std.vmath`, `std.reflect` (`TypeInfo`, `Any`) |
| **Concurrency** | `std.sync` (threads, `Mutex`, `RwLock`, `Cond`, `Event`, `Semaphore`, `Once`, `Barrier`, `WaitGroup`), `std.jobs` (a pool of threads, `Scratch`), `std.atomic`, `std.chan` (bounded MPMC `Chan[T]`), `std.spsc` (lock-free SPSC ring), `std.workdeque` (a work-stealing deque) |
| **OS, I/O & Networking (Win32)** | `std.io` (a console is given text, whatever its code page; a file or a pipe the bytes themselves), `std.fs`, `std.net` (TCP/UDP, IPv4 and IPv6), `std.iocp` (IOCP event loop), `std.pipe` (Named Pipes), `std.proc` (child processes), `std.env`, `std.dynlib`, `std.time`, `std.date`, `std.zone` (time zones), `std.term`, `std.clip`, `std.reg`, `std.sys`, `std.cpu` |
| **Testing & Tracing** | `std.testing`, `std.assertion` and `std.testrun` (what `assert` and the test runner use), `std.trace` |
| **Raw Windows Bindings** | `std.win32` (core kernel32/user32), `std.winsock` (ws2_32), `std.windows` (`std.windows.Win32.*`, generated from `windows-sys 0.61.2`) |

---

## 8. First-Party Kits (`kit`)

A linked kit has a reference of its own: what it holds, and what it expects of its caller. For the rest, each module opens with what it is for: `strata doc kit/<name>` lists a kit's modules, and `strata doc` on one of them writes out its interface.

| Kit | For | Modules |
| --- | --- | --- |
| [`kit.anim`](kit/anim/README.md) | rigs, clips, playing, blending, graphs, motion matching, solvers, ragdolls, faces, skinning, retargeting, rigging a mesh, crowds, tweens and flipbooks | `clip.*`, `crowd`, `draw`, `face.*`, `file.*`, `graph.*`, `lines`, `matching.*`, `player`, `pose.*`, `rig.*`, `setup.*`, `skin.*`, `solve.*`, `value.*` |
| [`kit.audio`](kit/audio/README.md) | playing, mixing, streaming, sounds in a world, effects, sound files, recording, measuring | `bank`, `block`, `codec` (and `codec.*`: `adpcm`, `any`, `celt`, `flac`, `flac_write`, `mp3`, `ogg`, `opus`, `opus_write`, `qoa`, `range`, `silk`, `tags`, `vorbis`, `wav`, `windows`), `clock`, `cue`, `delay`, `device` (and `device.*`), `filter` (and `filter.ladder`), `fx` (and `fx.*`: `body`, `chorus`, `compressor`, `convolution`, `drive`, `dynamic`, `echo`, `equalizer`, `gate`, `laws`, `limiter`, `phaser`, `pitch`, `reverb`, `shift`, `split`, `sweep`, `transient`, `tremolo`, `vocoder`, `width`), `measure.*` (`beat`, `level`, `loudness`, `pitch`, `ring`, `spectrum`), `microphone`, `mixer` (and `mixer.*`: `desk`, `limit`, `look`, `snapshot`, `steer`, `window`), `oversample`, `param`, `past`, `resample`, `sound` (and `sound.*`: `edit`, `overview`, `repair`, `stretch`), `space` (and `space.ears`, `space.field`, `space.rooms`), `speakers`, `speech.*` (`arrive`, `detect`, `echo`, `floor`, `level`, `noise`, `pieces`), `stream` (and `stream.pages`), `talk`, `text`, `tone`, `track`, `units`, `vary` |
| [`kit.camera`](kit/camera/README.md) | cameras of every kind, in space and in a plane, and what they need: walls, framing, shakes, lenses, several pictures | `boom`, `bounds`, `chase`, `clear` (and `clear.feel`), `comfort`, `eye.*`, `flat` (and `flat.*`), `fly`, `frame.*`, `ground`, `lens` (and `lens.*`), `look`, `nudge`, `orbit`, `placed`, `pose`, `rail`, `settings`, `shake`, `shot` (and `shot.score`), `switch`, `touch`, `view.*`, `zone` |
| [`kit.compress`](kit/compress/README.md) | Zstandard, LZ4, DEFLATE and its wrappers, Brotli, xz and fourteen more; archives of ten kinds, opened safely; packers for records, numbers and texts; patches; the parts for a format of one's own | `any`, `ar`, `archive`, `base.*`, `brotli`, `bzip2`, `cab`, `chunks`, `cpio`, `crc`, `deflate`, `format`, `gdeflate`, `gzip`, `iso`, `lha`, `lz4`, `lzf`, `lzfse`, `lzip`, `lzma`, `lzms`, `lzo`, `lzss`, `lzw`, `lzx`, `numbers`, `patch.*`, `ppmd`, `rows`, `rpm`, `seven`, `snappy`, `tar`, `texts`, `wim`, `xpress`, `xz`, `zip`, `zlib`, `zstd` (and `zstd.*`) |
| [`kit.crypto`](kit/crypto/README.md) | keeping secrets, passwords, signing, sending to a public key, tokens; the ciphers, hashes and exchanges of protocols | `seal` (a text or a file kept secret), `locks` (what `kit.compress` needs to open and lock archives), `steady` (whether a function's time tells of a secret, for tests), `sign` (Ed25519), `password` (Argon2id: kept, checked, a key made of one), `token` (JWT: HS256, EdDSA, ES256, RS256), `otp` (an authenticator's codes and its `otpauth://` addresses), `box` (what only one other can read: HPKE); for protocols and formats `raw.aegis`, `raw.aes`, `raw.blake2`, `raw.blake3`, `raw.chacha` (ChaCha20-Poly1305, XChaCha20), `raw.field`, `raw.hkdf`, `raw.mldsa` (ML-DSA-65), `raw.mlkem` (ML-KEM-768, ML-KEM-1024), `raw.nist` (P-256, P-384), `raw.rsa`, `raw.sha1`, `raw.sha3`, `raw.wipe`, `raw.x25519` |
| `kit.data` | text and binary formats | `asn1`, `cbor`, `codec` (base32, base58), `csv`, `hexdump`, `ini`, `msgpack`, `pem`, `protobuf`, `spdx` (licence expressions: `parse`, `format`, `permits`, `license`), `spdx_data`, `toml`, `xml` |
| `kit.ds` | data structures and graph algorithms | `astar`, `bloom`, `bvh`, `counter` (how often each value was seen, and the most common), `dijkstra`, `dsu`, `ecs`, `fenwick`, `flow`, `graph`, `history` (what was done, to be undone and done again in steps), `interval_tree`, `kdtree`, `lru` (the last keys used, and their values), `memo` (a function's results, kept by its arguments), `quadtree`, `roaring`, `segtree`, `select` (the smallest few, the middle one or the one at any place, without sorting), `slotmap`, `trie` |
| `kit.fs` | safe saving, watching folders, choosing files, and a log that stays small | `logfile` (an `io.Writer` for `std.log`: whole lines, each in the file as it is written, a full file numbered and the oldest removed: `LogFile.open(path, Options { limit, keep, reach }, alloc)`, `path`, `close`), `pick` (the files a list of patterns such as `src/**/*.str` and `!build/` picks: `Picker.parse`, `load`, `files`, `picks`), `save`, `watch` (a folder's changes as they happen: `open`, `Watcher.wait`, `stop`, `close`) |
| [`kit.input`](kit/input/README.md) | actions, bindings, gamepads | `gamepad`, `labels`, `router`, `window_adapter`, `xinput` |
| [`kit.jobs`](kit/jobs/README.md) | job runtime, parallel algorithms | `parallel`, `runtime` |
| [`kit.math`](kit/math/README.md) | turns, shapes, curves, numbers of every kind, equations, transforms, special functions, statistics | `angle`, `axes`, `constant`, `curve` (and `curve.*`: splines, NURBS, tables, scattered points), `dualquat`, `ease`, `euler`, `fourier` (and `fourier.*`), `matrix` (and `matrix.*`: solving, least squares, eigenvalues, sparse), `number.*` (`big`, `count`, `decimal`, `dual`, `fixed`, `interval`, `modular`, `pair`, `permutation`, `prime`, `rational`, `real`, `ulp`), `pack`, `polynomial` (and `polynomial.*`), `quat`, `shape` (and `shape.*`: rays, nearest points, culling, outlines, hulls, triangles), `solve.*` (roots, least values, areas, motion, plans), `special.*`, `spring`, `stats` (and `stats.*`: distributions, tests, regressions, histograms, growth), `trs`, `view`, `wiggle` |
| `kit.media` | image files | `codec.*` (`bmp`, `exr`, `hdr`, `jpeg`, `jpeg_write`, `png`, `qoi`, `tga`, `tiff`, `webp`), `icc`, `image`, `metadata`, `mip`, `raster` |
| `kit.model` | model files and what is wrong with them: glTF, OBJ, VRM | `check`, `draco`, `glb` (writing), `gltf`, `lines`, `material`, `mesh`, `meshopt`, `mtl`, `obj`, `tiled`, `udim`, `vrm`, `wavefront` (writing) |
| [`kit.music`](kit/music/README.md) | scores, sequencing, mixing, adaptive music | `adaptive`, `arrangement`, `bass_bus`, `bounce`, `conductor`, `cuts`, `edit`, `focus`, `freeze`, `gen`, `harmony`, `input`, `media`, `midi`, `mix`, `ostinato`, `performance`, `phrase`, `player`, `production`, `project`, `resample`, `score`, `sequencer`, `session`, `timeline`, `transport` |
| [`kit.nav`](kit/nav/README.md) | navigation meshes, planning, crowds | `bake`, `crowd`, `dynamic`, `field`, `follow`, `freight_scene`, `links`, `mesh`, `plan`, `query`, `raster`, `types` |
| `kit.net` | protocols over a stream | `dns`, `frame`, `http`, `https`, `route` (a method and path matched to what handles it), `ws` |
| [`kit.openpbr`](kit/openpbr/README.md) | OpenPBR materials on the CPU | `bsdf`, `color`, `energy`, `ggx_table`, `io`, `paint`, `render`, `surface`, `texture` |
| [`kit.physics`](kit/physics/README.md) | kinematic bodies, meshes, a character mover | `broadphase`, `mesh`, `pogo`, `world` |
| `kit.pixelbuffer` | a window's pixels | `buffer` (`Pixels`, `PixelBuffer`), `presenter` |
| [`kit.procgen`](kit/procgen/README.md) | noise, sampling, heightmaps | `heightmap`, `noise`, `sample` |
| [`kit.random`](kit/random/README.md) | keyed randomness and fair draws | `bag`, `feel`, `key`, `pick`, `stream` |
| `kit.sfx` | playable sound events | `event`, `routing`, `speed`, `world` |
| [`kit.synth`](kit/synth/README.md) | synthesizers, samplers, instruments | `archive`, `assets`, `bank`, `catalog`, `club`, `control`, `core`, `deep`, `design`, `disk`, `drums`, `engines`, `factory`, `fm`, `fx`, `granular`, `graph`, `induction`, `insert`, `instrument`, `instrument_model`, `mapping`, `material`, `modes`, `motion`, `parameters`, `patch`, `patch_io`, `percussion`, `performer`, `phonetics`, `sample_data`, `sample_map`, `sampler`, `saw_drive`, `sfx`, `sinc`, `source`, `stack`, `studio`, `sub_voice`, `take`, `terminal_sfx`, `timbre`, `values`, `voice` |
| `kit.text` | fonts, layout, editing, parsing | `atlas`, `blocks`, `case`, `cmap`, `diff`, `edit`, `filename`, `font`, `fontbook`, `fuzzy`, `game`, `glob`, `glyph`, `grapheme`, `grapheme_data`, `label`, `lex`, `lines`, `markdown`, `paragraph`, `plain`, `rope`, `runs`, `semver`, `slug`, `slug_gdi`, `storage`, `table`, `template`, `typography` |
| [`kit.texture`](kit/texture/README.md) | procedural textures and their files | `bake`, `basis.*` (`etc1s`, `uastc`), `block.*` (`bc3`, `bc7`, `blocks`, `decode`), `dds`, `ktx2`, `pages`, `paint`, `pixels`, `recipe`, `stream` |
| `kit.time` | a steady game loop | `pace` |
| [`kit.ui`](kit/ui/README.md) | desktop controls and game screens | `chrome`, `controls`, `controls_rt`, `draw`, `input`, `l10n`, `label_adapter`, `layout`, `number`, `outline`, `replay`, `runtime`, `style`, `template`, `textarea`, `textfield`, `textinput`, `virtual`, `widgets`, `window_adapter`, `workbench` |
| `kit.vector` | paths, rasterizing, SVG | `cache`, `fixtures`, `paint`, `path`, `raster`, `svg`, `svg_path`, `tess`, `trace` |
| [`kit.vk`](kit/vk/README.md) | Vulkan bindings | `api`, `dispatch`, `loader` |
| `kit.window` | windows and their events | `app`, `clipboard`, `event`, `frame`, `icon`, `ime`, `keys`, `paint`, `raw_mouse`, `run`, `sys` |

---

## 9. Project Manifest (`strata.toml`)

A manifest contains `[package]`, `[dependencies]`, `[workspace]`, or a combination:
- **`[package]`**: `name`, `version`, `kind` (`"exe"` | `"gui"` | `"dll"` | `"kit"` | `"megakit"`: a workspace of kits released as one, its members' modules `kit.<megakit>.<member>.<module>`, a member giving no version or dependencies of its own), `entry` (programs only), `stack` (optional thread stack size in bytes, programs only), `license` (an SPDX expression, `"MIT OR Apache-2.0"`), `icon` (`"art/ridge.ico"`, programs only) and `description` (a few words), which Windows shows of the program with its name and version, `files` (`["theme.css", "sounds"]`: files and whole folders of the package that go with the program), `objects` (`["native/sqlite3.obj"]`: the object files its `extern "obj"` names are in, joined into the program). `strata build` puts them beside the program under the same paths, and those of each kit the program imports under `kit\<name>\`: it copies what changed, takes away what it put there that is no longer listed, and touches nothing else. `run` and `test` copy nothing. A program finds one with `env.file`
- **`[dependencies]`**: `kit_name = "exact_version"`; a megakit whole (`demo = "1.0"`) or one member and what it imports (`"demo.render" = "1.0"`)
- **`[dev-dependencies]`**: `kit_name = "../folder/of/the/kit"`, a kit used from its folder while neither is released; such a package is not installed or packed
- **`[workspace]`**: `members = ["dir1", "dir2"]`
- **`[test.<name>]`**: a profile, a group of tests with a name (§11): `only`, `under`, `build` and `timeout`
- **`[rails]`**: rails' settings (§12): `licenses`, the licences accepted in the kits used; a check moved to another level (`memory = "moderate"`); `seeds` and `full-seeds`

---

## 10. CLI & Tooling (`strata`)

All commands accept `--quiet` / `-q`, and `--max-memory <GB>`: the most memory the compiler takes, half the machine's when not given. One that needs more says so, writes nothing and exits with 1.

| Command | Purpose |
| --- | --- |
| `strata new <name> [--kit \| --megakit]` | Scaffold a program, a kit, or a megakit with a member `core` |
| `strata build [file.str] [-o <out>] [--gui] [--dll] [--obj] [--debug] [--stack <size>] [-p <member>]` | Compile to PE32+ exe/gui/dll or COFF `.obj`; `--debug` enables runtime checks; a program or DLL gets a `.pdb` beside it, and a DLL a `.lib` for C's and Rust's linkers |
| `strata run [file.str] [--debug] [--stack <size>] [-p <member>] [-- args...]` | Build and execute |
| `strata test [file.str] [name] [--debug \| --both] [--list] [--json] [--no-cache] [--profile <name>] [--timeout <s>] [--mutant <n>] [--stack <size>] [-p <member>]` | Run `test "..."` blocks, or those whose name contains `name`: a failure or crash is one test's and the rest run; a test using a module `var` or expecting a stop runs alone; files in parallel |
| `strata bench [file.str] [name] [--profile <name>] [--timeout <s>] [--stack <size>] [-p <member>]` | Time the `bench "..."` blocks, or those whose name contains `name`, one at a time in release (see §11) |
| `strata bench <file.str> --runs <n>` | A program as a whole: the time to build it, the size of its code and file, and the shortest, middle and longest of `n` runs |
| `strata check [file.str] [--json] [-p <member>]` | Typecheck without codegen, and work out every constant: the file and its tests, or the project with every file's tests. The first error of each function is told, and what only follows from one is not; an error in a type, a signature or an import ends the check. The first 20 are printed and the rest counted; `--json` has them all. `build`, `run` and `test` tell the same |
| `-` as the file of `build`, `run`, `test`, `check` | Source from standard input, as `stdin.str` here (`build -` needs `-o`) |
| `strata clean` | Remove the `build` folder of the project or workspace here, and nothing else |
| `strata kit install [folder] \| pack [folder] \| list \| remove <name> [version] [-o <out>]` | Manage installed kits: a megakit is packed and installed whole, its members' imports recorded, and `list` shows its members; `remove` takes one out of the store, its version named where there are several |
| `strata where` | Show toolchain, kit store, and project paths |
| `strata fmt [file.str \| folder] [--write\|-w] [--check]` | Format source canonically: one file, every `.str` file under a folder, or under the folder it is run in, but for what a link in it leads to. A call's arguments, a record's or an array's values and a function's parameters that would end past 100 columns go one to a line (an array of short values as many to a line as fit), and a comment among them keeps its place. `--check` names each file that needs formatting and fails if any does |
| `strata lint [file.str \| folder]` | Check and emit hints: `redundant_snode`, `redundant_cast`, `catch_is_try`, `redundant_types` (type arguments the arguments or the place say already); and of patterns `match_is_eq` (a `match` on one value that carries nothing, and `_`: `==`), `chain_is_match` (three or more tests of one thing with `==`: a `match`), `same_arms` (arms that do the same: `\|`) and `test_in_pattern` (a name bound and at once tested: the test in its place). An editor makes the change each asks for |
| `strata doc <file.str \| folder> [--all] [-o <out.md>] [--into <file.md>]` | Generate Markdown API docs |
| `strata lsp [--lint]` | Language Server Protocol server (diagnostics, hover, definition, references, completion, signature help, inlay hints, document symbols, formatting, rename, code actions). Its diagnostics are what `strata check` finds, the tests included: a syntax error as the edit makes it; type errors, undefined names, escapes and warnings once the edits pause for 150 ms, checked on a thread of its own with the open documents' unsaved text, so requests are answered meanwhile and a check an edit overtakes is not shown. An error in a file that is not open is shown in that file. A document none of whose program's files changed is not checked again. Hover, definition and completion answer from the last check that found no error: a local's type and declaration, a function's whole signature, a method or field by what its receiver is (in whichever file declares it, `std` included), an item of the module a `use` names, and after `v.` the fields and methods of what `v` is, an interface's own functions and those that take `v` first among them, where a pattern begins the variants of what is matched; inlay hints name the parameters of the function each call means. `--lint` adds `strata lint`'s hints and their quick fixes |
| `strata symbols <file.str>` | Emit JSON symbol outline |
| `strata ir <file.str> [--debug] [--lines]` | Print optimized Strata IR |
| `strata disasm <file.str> [--debug] [--lines]` | Disassemble compiled x86_64 machine code; `--lines` shows the source line each piece of an optimized build came from |
| `strata dump <file.str> [--dll]` | Show sections, imports, exports, and symbols |
| `strata inspect <file.exe\|dll>` | Inspect any Windows PE32+ binary |
| `strata link <a.obj> <b.obj>... [-o <out.exe>] [--gui] [--stack <size>]` | Link AMD64 COFF object files into a program that moves when loaded (base relocations, ASLR), as a direct build does. What the program is comes from the command line alone: a console program with a 2 MiB stack unless `--gui` or `--stack` says otherwise |
| `strata ar create <out.lib> <a.obj>... \| list <in.lib>` | Create or list COFF archives |
| `strata rails [level] [--check...] [file.str] [options]` | Start rails (`strata-rails.exe`, beside the compiler; built and released with it, and refusing another build's compiler) with these arguments; with neither a level nor a check it lists them (§12) |
| `strata version [--build]` (`-V`, `--version`) | Print compiler version, or with `--build` the build (`help`, `-h`, `--help` for usage) |

### Environment Variables
- `STRATA_HOME` — overrides the toolchain root (`std/` and `kit/` location)
- `STRATA_KITSTORE` — overrides the installed-kits store directory

### Repository Generator Scripts (`tools/`)
- `gen_windows.py` / `windows_batch.py` — Win32 bindings generator (`std.windows`)
- `gen_vk.py` / `check_vk.py` — Vulkan bindings generator/checker (`kit.vk`)
- `gen_graphemes.py` — Unicode grapheme table generator (`kit.text.grapheme_data`)
- `gen_spdx.py` — SPDX License List table generator (`kit.data.spdx_data`), from the list's `licenses.json` and `exceptions.json`

## 11. Testing

### Writing tests

- A test is `test "name" { ... }`, at the top level of any file. A test of one module sits in that module's file, after its code under a `Tests` heading; a suite that spans modules is a file of its own in `tests/`.
- `test "name" expects panic("text") { ... }` passes only if the program stops while it runs, with what it printed containing `text`: a failed `assert`, a `panic`, or a check of a `--debug` build. It runs in a process of its own; a program run on its own, outside `strata test`, skips it.
- `try` in a test fails it when there is an error, and the message gives the line, what was tried and the error as `{}` prints it. The test returns, so its `defer`s run, and what is reported is the error and not what it left behind. An error is not a stop: a test that `expects panic` is failed by one too. A function the test calls, or one written in it, is no test: there `try` needs an error union to return.

```text
map.str:2: try load("tests/fixtures/small.map", &testing.alloc) failed
    the error: LoadErr.BadHeader(7)
```

- A test that bounds how work grows counts the work (comparisons, nodes visited) rather than timing it, and may assert the shape of its growth with `kit.math.stats.growth` (`growth.counts_at_most(sizes, counts, growth.Growth.NLogN)`) instead of a fixed limit.
- `test` before any other item makes it part of the file's tests: `test use std.testing`, `test fn helper() -> i64`, `test type`, `test let`, `test var`, `test extern`. Every build except the file's own test build drops the file's tests and these items when it reads the file, so a program that imports the module never loads what its tests use. In the file's own test build they are a module of their own, after every other: it sees all of the file's items, private ones too, and the file's imports, and may import a module that imports the file (the tests of `std/fs.str` use `std.testing`, which uses `std.fs`). The rest of a library file keeps the name an import gives it (`std.fmt`), so `fmt.write` and `atomic.fetch_add` reach the compiler's own forms. A `test` item cannot be `up`, nor be a member of an `snode`.

### Asserts that explain themselves

A failed `assert(cond)` writes, to standard error, the place and the condition as written, then the values it was about, lined up, and stops the program:

```text
map.str:9: assert(near(got, want, 0.001)) failed
    got:  0.75
    want: 0.5
    in the loop: i: 3
```

- In what `strata test` builds, shown are both sides of a comparison; where the condition is a call that gives a `bool`, its arguments, and before them what a method was called on; and the variables of the loops around the `assert`, in its own function. A value is written as `{}` prints it, whatever its type: records, arrays, slices, choices with what they carry, a `?T` of these.
- Not shown: literals, which the condition has already, and pointers; of a `?*T`, that it is `null`, and one inside a record as `&...`.
- A text of more than 100 bytes, or an array of more than 24 items, is shown in part, from a little before the first place it differs from what it was compared with, and the message says where that is.
- Any other program shows the operands of a comparison, on a line each: numbers, `bool`, `str`, a choice whose variants carry nothing (by its variant's name), and a `?T` of one of these.
- Each operand is worked out once, before the comparison; `&&` and `||` stop where they would. `a && b` shows its first false part; `a || b` shows every part, and `!(a || b)` is shown as `!a && !b` would be. An assert may span lines.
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
| `testing.alloc` | An allocator over the heap that keeps each block's size beside it. A free or resize at another size stops the test, naming both sizes; a block freed twice stops it; a block not given back by the end of the test fails it, with the count and bytes. In `--debug` a freed block is filled with `0xDD`, and one written to after stops it; rails sees its blocks as the heap's own. It may be given blocks and take them back on any thread. Functions that hand back arena-style results (with a NUL after text) take an arena over it: `var arena = mem.Arena.new(&testing.alloc)` then `defer arena.destroy()`. |
| `testing.skip(why)` | Ends the test where it stands, neither passed nor failed, as for want of a sound device: `test name ... skipped: why`. It leaves as `panic` does, so nothing need follow it (`open() catch testing.skip("no device")`), and `defer`s do not run. It is tried again each time. |
| `testing.rounds()` | What a `bench` loops over, below. |
| `testing.keep(&x)` | Takes the value of `x` as used, and as perhaps changed: the compiler neither leaves out what made it nor goes on as if it knew it. No code. |
| `testing.temp_dir() -> str` | A folder of the test's own, made empty when first asked for: removed when the test passes, kept and named when it fails. |
| `testing.near(a, b, within) -> bool` | Whether two floats, both of one type, are within `within` of each other, that much included. A NaN is near nothing; an infinity is near itself. |
| `testing.check(property, runs)`, `check_from(seed, property, runs)` | Tries a property, a `fn(*testing.Source) -> bool`, on `runs` made-up inputs, the same at every run unless given another seed. If it is false for one, the test fails, and shows the values of the smallest input found that does it, with the seed. |
| `testing.Source` | What a property asks for its values: `int(lo, hi)`, `boolean()`, `text(alphabet, max_len)`, `ints(lo, hi, max_len)`, `choice(bound)`, a `u64` from 0 to `bound`, and `more()`, whether a collection being made takes one more. `&src.arena` is memory for what the property makes besides. |
| `testing.out(s)`, `outln(s)`, `out_i64(n)`, `outln_i64(n)`, `printed() -> str` | What a test gathers to compare instead of printing: one buffer, emptied as each test begins. |
| `testing.fixture(path) -> []u8` | A file read from the project's root, there until the test ends, and reported as the test's (in `--json`'s `fixtures`); a changed fixture runs the test again even when it passed before. |

A test runs in its project's root folder, so fixtures are named as the repository names them.

### Benches

```strata
bench "sort 256 numbers" {
    let xs = shuffled(256)              // set-up, not timed
    loop _ in testing.rounds() {        // only this is timed
        var w = xs
        sort.sort(w[..], by_size)
    }
}
```

- A `bench "name" { ... }` stands beside the file's tests, may use what its `test` items give, and is built only in the file's own test build. It holds one loop over `testing.rounds()`, at its own level; what is above the loop is set-up and what is below it is after the clock. The loop's variable is the number of the round.
- `strata bench` finds how many rounds take 2 ms, times 21 such runs, and gives the time of a round in the fastest and in the middle one, with the change since the last time on this machine. It is called a change only where the middle halves of the two lots of runs do not meet. `strata test` works each bench once, for one round, untimed. Nothing passes or fails by its time.
- What is timed is not left out. In each round, what the body reads from outside (the bench's variables, the module's, anything in memory) is taken as perhaps changed since the last, and what each statement of the body works out as used: a `let`, a `var` as the round leaves it, an expression whose value nothing takes, and a variable from outside that the round gives a new value. A literal is no variable: `fib(30)` may be worked out once when compiling, where `fib(n)` with `let n = 30` above the loop is not.
- What is worked out deeper, inside a loop or an `if` of the round, and then goes nowhere, may be left out: `testing.keep(&x)` there takes it as used.
- A round is worked to its end: no `break`, `continue` or `return` leaves it. A failed `assert`, or an error a `try` meets, fails the bench.
- An empty round takes about a processor's cycle.

```text
sort 256 numbers                        5.04 us   middle    5.10 us   no change
parse a date                           25.28 ns   middle   25.39 ns   9.3% slower, middle was 23.23 ns
```

### `--debug` stops

A `--debug` build checks integer results, division, shifts, indexes, iterators of a map or a `Deque` used after it changed, collections used from two threads, a `let` or a parameter changed through a view of it, pointer alignment, and choice tags; `mem.heap` checks every free and resize, fills fresh blocks with `0xCD` and freed ones with `0xDD`, and keeps the last 64 freed blocks back to catch a write after the free. A slice of a `Vec` kept while the `Vec` grows or is freed is such a block's memory: a read of it gives `0xDD` bytes and stops nothing, and `strata rails --memory` finds it. Every stop (these checks, `panic`, `unreachable`, a failed `assert`) then writes the stack, innermost first, as the file and line of each frame's statement; code the compiler inlined shows its own line and then the line of the call.

### The runner

| Behaviour | Detail |
|-----------|--------|
| One process a file | A file's tests run in one process, one after another. A test announces itself as it starts and passes; when the process stops (a failed `assert`, a crash, a time limit), the test running then has failed and a new process carries on from the next. |
| Running alone | A test that expects a stop, or that reaches a module-level `var` of the program (or of the file tested, even in `std`) through direct calls, runs in a process of its own. |
| Time | A test running past 10 seconds is reported while it runs; one running past `--timeout` (120 seconds unless given) has failed. |
| Output | `test name ... ok`, or `bench name ... ok` (or `ok (cached)`, `FAILED`, `skipped: why`) as each test ends, with what it printed; the failures again at the end; then `N test(s) passed.` or `N passed, M failed.` (exit status 1), with `K filtered out` and `(N cached, N skipped)` when there are any. |
| Choosing | `strata test` runs every file of the project here, those of `src` and of `tests`, in parallel, reporting in their order; `strata test file.str` one file; a second argument (or a lone one not ending `.str`) runs the tests whose name contains it. |
| Profiles | `--profile quick` runs the tests of `[test.quick]` in the `strata.toml` here, or in the one nearest the file given: `only = ["tests/audio_*", "audio"]`, files and folders from the manifest's own, `*` standing for any part of a name; `under = "100ms"`, those that took less when they last ran in that build, or have not run yet; `build`, `"release"`, `"debug"` or `"both"`; `timeout = "30s"`. Each may be left out. An option on the command line wins over the profile's, and a file or a name narrows the group further. The run ends with how many tests the profile left out, in every build run. A profile that does not exist is an error, and so is an entry of `only` that matches no source file. `strata bench` takes the same option, and always times the release build. |
| Builds | Release by default; `--debug`; `--both` runs release then `--debug`, naming the build beside each test. |
| `--list` | Lists the tests instead of running them. |
| `--json` | One line of JSON a test, and nothing else on standard output: `{"name", "file", "mode", "result", "cached", "time_ms", "output", "failure", "fixtures"}`, the result `passed`, `failed` or `skipped`, with `"reason"` when skipped and `"reached"` when the program records the points of its code each test reaches; a file that did not build gets a line of its own. |
| `--mutant <n>` | The test programs are told they are mutant `n` (`std.testrun.mutant`, an `i64`, so `n` is 0 to 9223372036854775807; 0, the default, is the program as written). For a tool, such as rails' `mutate`, that builds every mutant into one program behind a switch through a pass over the IR. |

### Caches

- Each file's test program is kept in the system's temporary folder (`strata-test-cache`), one for each file and build, and built again only when the compiler, the build or a file it is made from, source or embedded, has changed. Source from standard input counts as one file.
- A test that passed is not run again while its program and what it read are unchanged; it is reported `ok (cached)`, before the tests that run. Only passes are kept. What it read is its fixtures, each file it read through `std.fs` or `mmap.open`, what it asked of a file (`fs.exists`, `fs.is_dir`, `fs.file_size`), the folders it listed, each program it started and DLL it opened (`proc`, `dynlib.open`), the program's own DLLs with those they need from beside them, and each environment variable it asked `env.get` for, or all of them after `env.all`. A pass is not kept when one of those files changed or went away during the run, by a later test or an editor (a file the test made itself may go): what is there then may not be what the test read. The clock, a file's time, the network, what a program it starts reads and what a DLL it opens needs are not followed.
- A program no run has used for fourteen days is removed from the cache, looked for once a day.
- A kit builds to no file, so that it was checked is recorded beside the test cache (`strata-check-cache`): `strata build` with nothing changed says a kit is up to date and does not check it again.
- Builds of one project in one mode take turns: a `strata build` or `strata run` started during another waits for it, and then finds the project up to date.
- The runner holds a test program in a Windows job: what a test started ends with it.
- `--no-cache` builds and runs everything.
- Passes are kept for each `--mutant` apart, so a mutant never reuses the passes of the program as written.

### Room for mutation testing

`std.testrun` holds what a tool's pass over the IR needs to test the tests (rails' `mutate`):

| Name | What it is |
|------|------------|
| `testrun.mutant` | The mutant this run was given (`--mutant n`), read when the program starts; 0 for the program as written. A mutation point compares it with its own number. |
| `testrun.reached` | `?*u8`, one byte a point of the code, set by a pass when a test reaches the point; null when nothing records. After each test the runner is told which were set (`--json`'s `"reached"`), and they are cleared. |
| `testrun.reached_count` | How many points `reached` holds. |

### `cargo test`, and the kits' tests

`cargo test --release` runs the compiler's own Rust suites and, through `tests/strata_suites.rs`, `strata test --both` on every file of `tests/` and `std` that has a `test` block. A test kept in Rust tests the compiler itself (what it refuses, the IR, machine code and files it writes, its commands and its speed), and says why in its first line.

The kits are a project of their own, `kit/strata.toml`: `strata test --both` in `kit` runs every kit's tests, those in its modules and those in `kit/tests`, and is run before each release, once `cargo test` passes: a fault in the compiler shows there first, and in less time. A profile takes one area's, `strata test --profile audio`; `quick` takes those of any that finish in under 100 ms. A kit test that finds a fault in the compiler leaves a small test of that fault in `tests/`, where `cargo test` holds it.

---

## 12. Rails (`strata rails`)

`strata rails [level] [--check...] [file.str] [options] [-- program arguments]` starts
`strata-rails.exe`, released with the compiler and locked to its build. With no file it checks the
project in the current folder: each of its files with tests (its entry file if none has), by its
tests, but a program's entry as the program where neither a level nor `--test` is given. With
neither a level nor a check it lists them. It reports what it finds, on standard error (`--json`:
standard output, for tools); the exit code says only whether it could run: 0 it ran, 1 it could
not, 2 a command line it cannot read. `--deny-findings` asks for one more, for a step that must
fail when anything is found: 3 it ran and found something.

| Level | Checks | Beyond the checks |
| --- | --- | --- |
| `light` | `static` | the tests in `--debug`; no compiler warnings; every file as `strata fmt` writes it |
| `moderate` | `light`'s, `native` | the tests in release; the build made twice, byte for byte the same |
| `heavy` | `moderate`'s, `memory`, `threads`, `audit`, on the compiled engine | |
| `full` | `heavy`'s on the exact engine, `threads` in every order of a small test (up to 2000), then 100 seeds; `mutate` | |

A level runs its checks over the tests of a file that has them. A test that skips itself
(`testing.skip`) is counted apart, with its reason, and is no finding; `mutate` leaves it out. `memory` and `threads` run on the
compiled engine, their checks compiled into the program (many times faster than the interpreter,
and less exact: a pointer straying into another live block, the stack, where a leaked block was
made and the orders a run did not take are the exact engine's); `full`, `--exact`, `--seed` and `--exhaustive` run them on the
exact engine, an interpreter that also tries threads in orders of its choosing.

| Check | What it finds |
| --- | --- |
| `--memory` | the program in an interpreter: each load, store and free against a live block, bytes read before written, leaks |
| `--threads` | `memory` with threads in orders from seeds: races (happens-before), lock-order cycles, deadlocks, a thread `main` returns without joining |
| `--native` | the real program on rails' own `std`: guard pages, freed blocks kept unmapped, handles and locks checked |
| `--static` | without running: a must-free value dropped, a lock copied, a `panic` a test reaches; hints, such as a `var` that a thread writes and other code reads |
| `--audit` | coverage by module, the build made twice, a kit's `up` declarations against an installed version, dependencies, licences, the stack |
| `--mutate` | small changes to the code (`<` to `<=`, `+` to `-`, `||` to `&&`, a condition turned round) no test notices |

| Option | |
| --- | --- |
| `--test [name]` | the file's tests, or those whose name holds `name`, a result each |
| `--json` | the report for tools |
| `--exact` | `memory` and `threads` on the exact engine, the interpreter, as `full` runs them |
| `--native-calls` | on the exact engine, a foreign call with no shim made for real, the memory handed to it unchecked from then on |
| `--isolate` | on the exact engine, no environment, an empty file system in memory and a fixed clock |
| `--strict` | on the exact engine, every integer-to-pointer cast refused |
| `--seeds <n>`, `--seed <n>`, `--exhaustive` | how many thread orders `threads` tries; the one order to replay; every order |
| `--max-memory <GB>` | the most memory rails takes for one run (half the machine's when not given) |
| `--deny-findings` | exit code 3 when anything was found: a finding or a leak, a test that failed, a mutant no test noticed |
| `--against <version>` | the installed version of a kit whose interface `audit` compares it with |

### What each check does

A check that finds something stops that program or test where it found it, and reports what it
did, the stack, and the command that replays it; what it could not check is reported apart.

- **`memory`**, on the compiled engine: the program built on rails' own `std` with a pass that
  checks each load, store, copy and zeroing against a shadow of the heap. A byte outside a live
  block, after its free, or read before it was written stops it, as does a block freed or resized
  after its free, at another size or alignment, or at an address no block starts at. `std.mem`'s
  copies and Windows' and C's are checked where they are called, the written bytes going with the
  copy; what a call of Windows' reads or fills whose buffer and length rails knows (files, pipes, sockets,
  the console, random bytes, text from UTF-8 and to it) is checked as the program's own; a block handed to other
  foreign code may not be freed, and counts as written after it. A freed block waits in a 64 MiB quarantine before its
  room is used again. Where the program's `main` returns, each block never freed is reported by
  its size, and the replay of that run asks for the exact engine, which says where it was made
  (keeping that for every block would cost this engine half a microsecond an allocation). It sees
  the heap alone: a stray address that lands in another live block, a byte never written once it has
  been copied to a local, and mistakes with locals and module-level data are the exact engine's to
  find. On the exact engine, an interpreter of the checked program: every load and
  store against a live block and its bounds; a pointer made from an integer must land in a live
  block (`--strict` refuses every such cast); a `bool` or a choice is checked when loaded (one that only a
  pattern looks at, inside a record or behind a pointer, where no arm fits); `free`
  must give back the size it was made with; at exit every block not freed is a leak,
  with where it was made. Foreign calls go through shims of what `std` calls, any other stopping
  with its name unless `--native-calls` makes it for real (the memory handed over then unchecked; not where it
  holds an address, which foreign code could not follow);
  `--isolate` gives no environment, an empty file system in memory and a fixed clock. Rails takes
  at most half the machine's memory, or `--max-memory`.
- **`threads`**, on the compiled engine, as ThreadSanitizer: each thread started through `std.sync`
  keeps a vector clock; locks, condition variables, events, threads started and joined, Windows'
  own locks, events and waits, what goes through its pipes, sockets, completion ports and messages, and atomics in the order they ask for, release and acquire them;
  each 8 bytes of the heap, of the program's writable data and of the stacks of these threads keep up to four of the accesses made to
  them, and an access is a race with an earlier one by another thread that nothing orders before it, where
  either writes, unless both are atomic (what one atomic store released still counts as handed on after another store has replaced it; the exact engine lets it go); freeing a block writes all of it, and what those calls of Windows' read
  or fill is an access of the thread that calls. On the exact engine, where that is so of every call it knows:
  threads run in turn and then in orders from seeds (`--seeds`, 8 when not given), biased toward
  few preemptions (PCT), or every order up to 2000 (`--exhaustive`), each replayed by `--seed n`;
  a race by happens-before, a cycle in the order locks are taken even when the run did not
  deadlock, and a run where every thread waits.
- **`native`**: the real program on rails' own `std`: each heap block against a guard page, freed
  blocks held unmapped (the last 8192); a lock released by a thread that does not hold it, taken
  again by the one that does, waited on without it, or taken in a cycle of order; a one-time setup
  finished by a thread that did not begin it, or begun again by the one that did; a handle closed
  when it is not open, a thread waited on after its handle was closed, and the handles `std`
  opened that a test leaves open.
- **`static`**, with nothing run: findings for a value of a must-free type (one with `free`,
  `destroy` or `uninit`, or only `close`; a generic type that declares one is must-free in every
  instance, whether or not the program frees any) that a local holds and some path drops (one whose
  memory is given back, kept elsewhere or freed by its address is not dropped; one freed in a branch
  is taken as rightly kept or gone in the others, and one put in a record, an array or a tuple is not
  followed: `memory` tells of those as they run), a lock copied by value, and a
  `panic` with the words a test expects of one; hints for a module-level `var` written from code a thread
  starts in, with no lock, and read elsewhere (right where the thread is joined first; `threads`
  finds the races), an `as` that may cut a value short, a local hiding another, and
  integer-to-pointer arithmetic; and, per module, the casts, the pointer
  arithmetic and the foreign calls no check covers.
- **`audit`**: each module's lines of code no test reached (an arm of a `match` on a line of its own is one),
  and its functions no test uses at all; the build made twice and the
  bytes compared; a kit's `up` declarations, as `strata fmt` writes them without their comments,
  each constant's with its type, against an installed version (`--against`, or the only other
  one): one removed or changed is a breaking change; each
  dependency with its version, one used from its folder a finding; the project's and each kit's
  `license` checked against `[rails] licenses`; the compiler's warnings that a function takes a
  quarter of the stack or more.
- **`mutate`**: the program's own code changed after type checking (`<` and `<=`, `>` and `>=`,
  `==` and `!=`, `+` and `-`, `*` into `+`, a whole number into one more, `||` and `&&` one for the other, a condition turned round),
  every change built into one program behind a switch chosen as it starts; the tests run once,
  recording the points each reaches, then each change against only those tests, with a time limit a
  few times theirs. A change no test notices is reported by file, line and change, and one no test
  reaches apart; the compiler's own arithmetic for `a[i]` and `a[lo..hi]`, and `--debug`'s own
  checks, are not changed. The tests run for real, so code that writes or deletes files does so
  with the change in it.

A project's manifest adjusts rails in `[rails]`, each setting text:

| Setting | |
| --- | --- |
| `licenses = "MIT OR Apache-2.0"` | the licences accepted in the kits used, an SPDX expression `audit` checks each kit's `license` against |
| `memory = "moderate"` | a check moved to another level (any check's name, any level) |
| `seeds = "20"` | the thread orders the exact engine tries, given `--exact` |
| `full-seeds = "500"` | those `full` tries beyond the first 2000 of every order |
