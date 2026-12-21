# Strata v1.8.5 — Language, Library & Tooling Reference

Factual inventory of what is available in Strata `v1.8.5` (native Windows x86_64 codegen and PE32+ linker). For exact semantics, edge cases, or full API signatures, inspect the compiler source (`src/`), `std/`/`kit/`, or run `strata doc`.

---

## 1. Lexical Elements & Literals

- **Comments**: `// line`, `/* nested block */`, `/// item doc`, `//! module doc`
- **Integers**: decimal (`42`, `1_000`), hex (`0xFF`), binary (`0b1010`), octal (`0o755`), `u64` range literals
- **Floats**: `3.14`, `1e-8`, `2.5e3`
- **A number's type** is the one wanted of it, on either side of an operator (`2.0 * x`, `n + 1`); `i64` or `f64` where none is. So is that of a module-level `let` with no type written (`let RATE = 0.5`, `math.PI`)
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
| `*T` | Non-null pointer to one `T` (8 bytes); `p.name`, `p.x`, `p[i]`, `p.len` act on the `T`, `p.*` is all of it |
| `^T` | Non-null pointer into a row of `T`s (8 bytes), made by `^a[i]`; `p[i]` is an item, `p[a..b]` a slice, `^p[n]` the row `n` further along |
| `?T` | Optional `T` or `null` (`?*T`, `?^T` and `?fn(...)` are 8-byte null-pointer niches; other `?T` are value + 1-byte tag) |
| `[]T` | Slice `{ ptr: ^T, len: i64 }` (16 bytes); fields `.ptr`, `.len` |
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
- **Distinct**: `type Meters = distinct f64` (same representation, operators and literals as base; distinct for type checking); `type Vec3 = distinct [3]f32` is an array with methods of its own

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
- **Globals**: `let NAME: T = expr`, `var NAME: T = expr`, `threadlocal var NAME: T = expr`. A global's first value may hold functions (`let TABLE: [2]fn(i64) -> i64 = [one, two]`, a record with a `fn` or `?fn` field) and strings inside arrays and records (`let NAMES: [3]str = ["alpha", "beta", "gamma"]`); a global that holds a function is called by its name (`hook(1)`, `lib.hook(1)`). A `threadlocal var` cannot start as a function, and a choice with a function or a string in a payload cannot be a global's first value
- **Functions & Methods**:
  - `fn name(a: T) -> R { ... }`
  - Type-associated methods: `fn Type.method(self: *Type, ...) -> R` (callable via `x.method(...)` or `Type.method(&x, ...)`; UFCS also resolves `x.f(...)` to module function `f(x, ...)`, and so for an interface value whose interface has no method `f`)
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
- **Comparison**: `==`, `!=`, `<`, `<=`, `>`, `>=`. `==` and `!=` also compare records, tuples, arrays and choices, by contents: one of at most eight numbers where it stands, any other through `std.reflect`'s `eq`, by the same plan (an overlay or interface inside is refused when compiling); `str` is compared with `str.eq`
- **On fixed arrays of numbers**: the arithmetic, wrapping and bitwise operators, also with `=`, element by element on two of one type, or on one and a number (`p + v * dt`); `==` compares whole arrays. `v.x`, `v.zyx`, `v.rgb` pick elements of an array of 2 to 4 numbers by letter (`x y z w` or `r g b a`), and can be assigned to (`v.xy = [1.0, 2.0]`). `std.math`'s functions of one number type take an array an element at a time (`math.sin(v)`, `math.max(v, 0.0)`; `math.is_nan(v)` gives a `[N]bool`)
- **Logical**: `&&`, `||`, `!`
- **Assignment**: `=`, `+=`, `-=`, `*=`, `/=`, `%=`, `+%=`, `-%=`, `*%=`, `&=`, `|=`, `^=`, `<<=`, `>>=`
- **Memory & casting**: `&x` (a pointer to one thing), `^a[i]` (a pointer into a row, from item `i`; `i` may be the length), `p.*` (all of what a `*T` points to; not before a dot or brackets, which go through by themselves), `&p[i]` (one item of a row), `&x as ^u8` (one thing as a row of bytes), `x as T` (cast; `v as [3]f64` casts each number of an array), `a[i]` (index), `a[lo..hi]` / `a[lo..]` / `a[..hi]` / `a[..]` (slice)

### Control Flow & Statements
- **Bindings**: `let x = ...`, `var x: T = ...`, `let (a, b) = ...`
- **Conditionals**: `if cond { ... } else if ... { ... } else { ... }`, and `if` expressions
- **Loops** (optional `'label:` prefix; `break ['label]`, `continue ['label]`):
  - `loop { ... }` (infinite)
  - `loop cond { ... }` (while)
  - `loop i in start..end { ... }` (half-open integer range)
  - `loop x in iterable { ... }` and `loop i, x in iterable { ... }` (slices or any type with `fn next(self: *Self) -> ?T`)
- **Pattern matching**: `match expr { pat [if guard] => body, ... }` (statement or expression)
  - Patterns: `_`, integer literals, inclusive ranges `a..=b`, `bool`, `null`, variant patterns `Shape.Circle(r)` / `Circle(r)` / nested `Wrap(Inner(v), _)`, OR-patterns `A | B`. An arm that can never run is refused: one after `_`, a variant or `bool` written twice, an integer value or range that an arm above without a guard matches whole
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
- **Compile-time queries**: `sizeof(T)`, `alignof(T)`, `offsetof(S, field)`, `type_info(T) -> *reflect.TypeInfo` (read-only static metadata): a type's name is `type_info(T).name`, its fields `type_info(T).fields`, each with `name`, `offset` and `info.size` (`type_name` and the `field_*` queries were retired for these).
- **Numbers as text (`std.num`)**: `num.format_f64(x, out)` and `num.format_f32(x, out)` write the shortest text that reads back as `x` into `out` (`num.FORMAT_MAX` bytes), giving its length: decimals from 10^-5 to 10^16, whole numbers above in full, `1.5e-7` below, `nan`, `inf`, `-inf`, `-0`; `io.write_float` and `{}` write floats so. `num.parse_f64(s)`, `num.parse_f32(s)` read a float exactly, the nearest, ties to even (Clinger's fast path, Eisel and Lemire's method, an exact comparison past 19 digits): a sign, digits with `_` between two, `.`, an exponent, or `nan`, `inf`. `num.parse_int[T](s)` reads an integer of any type `T`, in base 10 or after `0x`, `0b`, `0o`, with `_` between digits; `OutOfRange` when `T` cannot hold it. `parse_f64_prefix`, `parse_f32_prefix` and `parse_int_prefix[T]` read from the start of a longer text and give the value and how many bytes it took. Errors: `NumErr.Empty`, `Invalid`, `OutOfRange`.
- **Integers and collections (M348)**: `u128.I128`, signed, beside `U128` with the same methods (and `neg`, `is_negative`, `mul_i64`; `divmod` rounds toward zero, the remainder taking the dividend's sign). `math.checked_add[T]`, `checked_sub[T]`, `checked_mul[T]`, `checked_neg[T]` for any integer type `T` give `?T`, null when the exact result does not fit. `Vec`'s `extend`, `insert`, `remove`, `swap_remove`, `truncate`, `resize`, `retain` and `last`. `sort.stable[T](s, cmp, alloc)` keeps equals in their order, with a buffer from `alloc`; `quicksort` needs none and does not. `str.is_digit`, `is_alpha`, `is_alnum`, `is_space`, `is_hex`, `is_ident_start`, `is_ident` (ASCII); `str.last_index_of`; `str.strip_prefix` and `strip_suffix` give `?str`; `str.eq_ignore_case` compares ASCII text without regard to case. `std` keeps no ordered map: sort a map's keys where their order shows; `kit.ds.btree` keeps a map in order as it changes.
- **Files and Windows text (M349)**: `fs.full_path(path, arena)` gives a path from the drive, `.` and `..` worked out (the file need not exist); `fs.modified(path)` gives when a file or folder was last written, in nanoseconds since 1970. `utf8.to_utf16(s, alloc)`, `utf8.from_utf16(w, alloc)` and `utf8.utf16_len(s)` convert exactly, both ways, refusing text that is not UTF-8 and a surrogate alone (`mem.wide_temp` and `mem.utf8_from_wide` stay for the Windows `W` calls).
- **Buffered output and the speed of `std` (M350)**: `io.Buffered.new(inner, buf)` is a `Writer` over another that holds what is written in `buf` (a slice the program gives, which must outlive it) and passes it on when `buf` is full or when the program calls `flush`; text as long as `buf` goes straight through. Nothing is flushed behind the program's back, and what is held when it stops is lost: write `defer out.flush()` beside making one. `str.eq` compares eight bytes a word, `mem.copy_bytes` copies in 64-byte blocks, `utf8.is_valid` passes over plain ASCII eight bytes at a time, and `StrMap` and `StrSet` hash text eight bytes at a time as `HashMap` does (so their order of iteration changed, which was never promised).
- **Processes and standard input and output (M351)**: `proc.Command { args, dir, env, stdin, stdout, stderr }` runs a program given as a list of arguments (the program first), each quoted for Windows by the rules `env.args` reads back, so a space, tab, quote or backslash in one arrives whole (`proc.command_line(args, alloc)` gives the quoted line; a program name holding a quote, a NUL anywhere, or text that is not UTF-8 is `ProcErr.BadCommand`). `dir` is the child's working directory; `env` changes this process's environment for it (`NAME=value` sets, `NAME` alone takes away, the rest passed on). Each stream is `Stdio.Inherit`, `Pipe` or `Discard`. `c.spawn()` gives a `Child` with `write_input`, `close_input`, `read_output` and `read_errors` on its pipes (a pipe read to its end is given back), `kill()` (the child and every process it started, through a job; exit code 1), `wait_for(ms)` (null while it runs) and `wait()`. `c.run()` gives its exit code; `c.capture(input, limit_ms, arena)` feeds it `input` and collects standard output and standard error apart into an `Output { exit_code, stdout, stderr, timed_out }`, killing it past `limit_ms` (none when 0); output is read until every process holding it has closed it. `proc.spawn`, `run` and `capture` taking one command line stay, passing it as it is. `io.read(buf)`, `io.read_all(arena)`, `io.read_exact(n, arena)` (null when input ends first) and `io.read_line(arena)` (without `\n` or `\r\n`; null at the end) read standard input through one buffer, so they mix; one thread reads at a time. `io.stdout` and `io.stderr` are `Writer`s (`io.Stream`), for `io.Buffered` and `fmt`. `println` and `eprintln` write the line and its end in one call, so threads printing at once do not split each other's lines.
- **The same bits everywhere (M353)**: every floating-point operation and every `std.math` function gives the same bits on every machine, in an optimized build and a `--debug` one, and when worked out while compiling (SPEC.md, "Floating point"); of two NaN operands the first one's comes out. The compiler never fuses, reorders or vectorises float arithmetic and uses no approximate or x87 instruction; a fused multiply-add is made only where `math.fma` is called by name, as `std.math`'s own functions call it, and it is exact; `std.math`'s tests pin a digest of each function's results. A function's results may change between versions of Strata, to make it more accurate or faster; in every version it is the same on every machine and within the accuracy its documentation gives, and the change is named in the roadmap's Progress Log.
- **Accurate math (M354, M388)**: `exp`, `ln`, `pow` and their kin (`exp2`, `expm1`, `log2`, `log10`, `log1p`, the hyperbolic functions and their inverses), `sin`, `cos`, `tan`, the inverse functions, `cbrt` and `hypot` are within 1 ulp of the exact result for every input, worked in one double (measured worst 0.50 to 0.86 ulp, against the C runtime's 0.53 to 1.21), most as quick as the C runtime's or quicker (`sin` and `cos` 7 ns, `exp` 4, `ln` 4, `pow` 16, `asin` 3; `tan` 13 against 11, `atan` 11 against 6); `sin`, `cos` and `tan` for every finite angle, however large (2/pi's bits). `exp`, `ln` and `pow` take tables of 128 entries as Arm's routines do, `sin`, `cos` and `tan` FreeBSD's polynomials, the inverse functions short tables of their own, each table worked out when compiling; each function calls `math.fma` by name and has no branch on its argument's value but to put a special or far argument aside. `pow` gives C's Annex F special values, a negative base with an integer exponent included. For an `f32` each has a kernel of its own, worked in `f64` with shorter polynomials and rounded once: the nearest `f32` on every input measured, `cbrt` within 0.501 ulp. `python -I tools/math_ulp.py --strata <compiler> [--crt] [--time]` measures them against Python's `decimal`.
- **The missing math (M355)**: `std.math` gains, for `f64` and `f32`, `asin`, `acos`, `atan`, `atan2`, `sinh`, `cosh`, `tanh`, `asinh`, `acosh`, `atanh`, `exp2`, `expm1`, `log2`, `log10`, `log1p`, `cbrt` and `hypot`, each within 1 ulp and nearly always the nearest double, with Annex F's special values; `fma(a, b, c)`, worked out in integers and rounded once, the same on every processor; `trunc`, `fmod` (exact), `copysign`, `frexp`, `ldexp` (rounding once), `is_nan`, `is_inf`, `is_finite`, `sign_bit`; `lerp(a, b, t)`, exact at both ends and monotonic; `INF`, `NAN`, `EPSILON`, `MAX` and `MIN_POSITIVE`. For integers of any width: `sat_add`, `sat_sub`, `sat_mul` (held at the type's limits), `div_floor` and `mod_floor` (rounding down: -7 and 2 give -4 and 1), `isqrt`, `ilog2`, `next_pow2` (`?T`), and `mul_wide(a, b)` (the 128-bit product of two `u64`s). Fast versions for hot loops: `fast_sin`, `fast_cos`, `fast_tan` and `fast_atan`, each documenting its error (1 to 3 ulp), deterministic and in the digests; since M389 the others, slower than the accurate ones M388 made, are gone, and for `f32` each is its default.
- **One name for each operation (M389)**: `std.math`'s functions take `f32` and `f64` alike, the argument's type choosing: `math.sin(x)`, `math.pow(x, y)`, `math.sqrt(x)`, where `sin_f32`, `pow_f64` and `sqrt_f32` were (a literal alone is an `f64`: `math.sin(0.5 as f32)`). `abs`, `min`, `max`, `clamp`, `sign` and `compare` take any number type, whole numbers too, where `abs_i64`, `min_i64` and their kin were; a whole number's power is `math.ipow(b, e)`, which stops the program for a negative `e`, where `pow_i64` was. For floats, a NaN comes through `min`, `max` and `clamp`, and `-0.0` is below `0.0` (IEEE 754-2019's `minimum` and `maximum`); `min_num` and `max_num` pass over a NaN. `compare` orders every float, `-0.0` before `0.0` and a NaN last, so `sort.quicksort(xs, math.compare)` needs nothing written. Gained: `sign`, `compare`, `min_num`, `max_num`, `next_up`, `next_down`, `modf`, `sin_cos`, `to_radians`, `to_degrees`, `mod_floor` for floats, `gcd` and `lcm` for any whole-number type, `fast_powi(x, n)` (its error in its comment), and the constants `LN10`, `LOG2E`, `LOG10E` and `SQRT2`. `PI`, `INF`, `NAN` and the rest take their type where they are used (`INF_F32` and `NAN_F32` are gone); a limit that differs by type is a function of it: `math.max_of[T]()`, `min_of[T]()`, `epsilon[T]()`, `min_positive[T]()`. A float's bits as data are the one NaN's for every NaN: `math.f64_to_bits`, `f32_to_bits`, `std.bin`'s writing and `std.reflect`'s hash; only a copy of its bytes keeps a NaN's own. The counts of bits are `std.bits`'s, `bits.popcnt`, `bits.ctz` and `bits.clz`, of any whole-number type in its own width, beside `bits.reverse` and `bits.is_pow2`. `python -I tools/mend_math.py <files or folders>` mends a program for these names.
- **Vectors, comparisons and matrices (M390)**: on fixed arrays of numbers, `std.math` has `dot` (any length and number type), `cross` (three elements), `norm`, `normalize` and `distance` (floats), and `sum`; `sum` and `dot` add in one order on every target, eight running totals joined in pairs, `dot` by the fused multiply-add past the eighth product. A comparison element by element is a function: `math.lt`, `le`, `gt`, `ge`, `eq` and `ne` give a `[N]bool` (`==` gives one `bool` for the whole); `math.select(c, a, b)` chooses by a `bool` or a `[N]bool`, both values worked out; `math.any`, `math.all`, and `bits.mask(c)`, a bit for each, to count and join. `min_element`, `max_element`, `min_index` and `max_index` by `min`'s and `max`'s rule. A matrix is an array of its columns, `m[c][r]`, the vector on its right: `math.mul(a, b)` for a matrix by a matrix or by a vector, `transpose`, `identity[T, N]()` and `from_rows` for any size, `determinant` and `inverse` for 2, 3 and 4 (an inverse that does not exist is the infinities and NaNs the arithmetic gives). `lerp` is worked out with no branch.
- **What the December 2026 review added and changed in `std`**:
  - `Vec`: `with_capacity(alloc, n)`, `get(at)` (a `?T`, null outside the length: the read by position every build checks, where `v.ptr[at]` is a bare pointer none does), `is_empty()`, `capacity()`. `remove(at)` and `swap_remove(at)` give the item and stop the program on a position outside the Vec, as a failed `assert` does; a `remove` by key or handle (`StrMap`, `HashMap`, `Pool`) gives `?T`, and a set's a `bool`.
  - `BitSet`: `difference_with`, `is_empty`, `iter()` (its set bits, ascending). `StrSet` is a `StrMap` from its keys to nothing, as `HashSet` is a `HashMap`. `mem.room_pow2(n, least)`: the power of two a table grows to, stopping past 2^62.
  - Numbers as text: `io.write_f64` and `{:.N}` write the exact decimal value rounded to `N` places, ties to even, and `fmt`'s `push_f64` is the same; a negative value that rounds to zero keeps its sign (`-0.00`).
  - `math`: `abs(-0.0)` is `+0.0`, for `f32` as for `f64`; since M389 a NaN comes through `clamp`, which gave `lo` for one.
  - `fmt.write_args`, `print_args`, `println_args` and `format_args` do the writing for the checked forms and take any text as the format: given one the compiler would have refused (a `{` never closed, a place with no value left) they stop the program.
  - `log.Logger.to(out, min_level, use_color)` writes to any `io.Writer`; `Logger.new` writes to standard output.
  - `date`: `format_iso8601` writes `.mmm` when the time has milliseconds, `parse_iso8601` reads a fraction of a second of any length, and there are `DateTime.to_unix_millis()` and `from_unix_millis(ms)`.
  - `fs`: `DirEntry.is_link` and `WalkEntry.is_link`; `remove_dir_all` removes read-only files too, and does not follow a link out of the folder.
  - `simd`: kernels over slices, `add_f64`, `sub_f64`, `mul_f64`, `div_f64`, the same four for `f32`, `add_i32` and `sub_i32` (`out`, `a`, `b`), with no copy; the fast form, where the vector types are values passed by copy. Each asks once whether the processor has AVX.
  - Windows text: `std.pipe`, `std.reg`, `std.clip` and `sys.hostname` use the `W` calls, so their text is UTF-8 both ways. `std.win32` no longer declares the `A` forms `std` does not use (`CreateFileA`, `DeleteFileA`, `GetFileAttributesA`, `CreateDirectoryA`, `RemoveDirectoryA`, `FindFirstFileA`, `FindNextFileA`, `LoadLibraryA`, `GetCommandLineA`, `GetCurrentDirectoryA`, `MessageBoxA`); `std.windows` has every one.
  - `iocp.Completion.error`: the Windows error of a completion that failed. `proc`: a child is handed only the handles meant for it.
- **Equality and hashing**: `reflect.eq(&a, &b)` and `reflect.hash(&a)` on any type `==` compares, by its plan; equal values hash alike. A NaN equals nothing, itself included (as IEEE 754 has it, and Go): a record holding one is not `==` to itself, and a key holding one is never found again in a `HashMap`, where each insert of it adds an entry. `std.map`'s `HashMap[K, V]` (`new`, `insert`, `get`, `get_ptr`, `contains`, `remove`, `len`, `clear`, `free`, `keys`, `values`, `entries`) and `std.set`'s `HashSet[K]` hold such keys by value, a `str` key as a view; `StrMap` and `StrSet` own copies of text keys.
- **`std.reflect` descriptors**:
  - `Kind`: `Void`, `Bool`, `Int`, `Uint`, `Float`, `Pointer`, `Row` (a `^T`), `Optional`, `Slice`, `Array`, `Record`, `Tuple`, `Overlay`, `Choice`, `ErrorUnion`, `Interface`, `Function`
  - `TypeInfo`: `kind`, `name`, `base: ?*TypeInfo`, `size`, `align`, `fields: []Field`, `variants: []Variant`, `elem: ?*TypeInfo`, `len`, `tag_size`, `tag_signed`, `flag_at`, `plan: []Step`, `plain`
  - `Field`: `name`, `offset`, `info`, `bit_offset`, `bit_width`; `Variant`: `name`, `tag`, `fields`, `plan`
  - A distinct type is described as itself (`type_info(Meters).name` is `Meters`), as its base is in everything else, with `base` its base's description; `base` is null for any other type.
  - `plan` is how a value is compared and hashed, written once per type: `Step { op, offset, len, info }`, `op` one of `Op`'s `Bytes` (the bytes as they are: 1, 2, 4 or 8, or a longer run), `Float` (by value), `Slice` (by its contents), `Array` (element by element), `Optional` (whether it holds a value, then the value), `Choice` (the tag, then the variant's `plan`), each by the description `info`, and `Refused` (an overlay or interface). Fields are flattened, padding left out, adjacent bytes merged; a type is `plain` when its plan is one run over all its bytes.
- **`type_info` needs no import**: the compiler loads `std.reflect` for a module that calls it, knowing it by its place in `std`; `use std.reflect` names its types. Descriptions are read when compiling too, in constants and module `assert`s (`let N: i64 = type_info(P).fields.len`); a constant cannot keep a description's address, which is compile-time memory's.
- **Binary data**: `std.mem`'s `Bytes`, a `distinct []u8`, converted to and from `[]u8` with `as` for nothing, is written as numbers (`[1, 255, 72]`) where a plain `[]u8` is quoted text.
- **Dynamic value inspection (`Any`)**: `reflect.of(&x) -> Any`, `Any.field`, `Any.len`, `Any.element`, `Any.target`, `Any.variant`, `Any.int`, `Any.float`, `Any.bool`, `Any.text`, `reflect.bit_field`. `std.reflect` imports nothing, so any module can read a description.
- **Writing values (`std.fmt`)**: `fmt.write_any(w, a)` writes any value as Strata would write it, text quoted with its control bytes and what is not UTF-8 escaped (`\n`, `\r`, `\t`, `\0`, `\xHH`); and the layout printers `fmt.write_type_info`, `fmt.write_struct_info`, `fmt.write_type_summary`, `fmt.write_field_line`.

---

## 6. Built-ins & Compiler Intrinsics

### Global Built-ins
| Built-in | Signature / Form | Description |
| --- | --- | --- |
| `sizeof(T)` | `-> i64` | Size of type `T` in bytes |
| `alignof(T)` | `-> i64` | Alignment of type `T` in bytes |
| `offsetof(S, field)` | `-> i64` | Byte offset of `field` in struct `S` |
| `type_info(T)` | `-> *reflect.TypeInfo` | Read-only compile-time type descriptor |
| `debug_build()` | `-> bool` | `true` under `--debug`, constant-folded to `false` otherwise |
| `assert(cond)`, `assert(cond, "fmt {}", args...)` | `void` | Runtime check in functions (a failure shows the condition, the values it compared and the message); compile-time check at module level |
| `panic(msg)` | `void` | Abort with message, file, and line |
| `unreachable()` | `void` | Abort with file and line if reached |
| `simd_f64x2_{add,sub,mul,div}(dst, a, b)` | `void` | 128-bit SSE2 packed `f64` |
| `simd_i32x4_{add,sub}(dst, a, b)` | `void` | 128-bit SSE2 packed `i32` |
| `simd_f64x4_{add,sub,mul,div}(dst, a, b)` | `void` | 256-bit AVX packed `f64` |
| `simd_f32x8_{add,sub,mul,div}(dst, a, b)` | `void` | 256-bit AVX packed `f32` |
| `simd_i32x8_{add,sub}(dst, a, b)` | `void` | 256-bit AVX2 packed `i32` |

### Compiler-Backed `std` Built-ins
- **`std.fmt`**: `fmt.print`, `fmt.println`, `fmt.write(writer, ...)`, `fmt.format(alloc, ...)` — compile-time checked format strings: `{}` and `{:[[fill]align][0][width][.precision][x|X|b|o]}` (`<`, `>`, `^`; `{{` / `}}` escapes)
- **`std.bits`**: `bits.shl`, `bits.shr`, `bits.rotl`, `bits.rotr`; `bits.mul_high`, `bits.mul_high_signed` (the high half of a 128-bit product) and `bits.swap_bytes`, each one instruction. `math.mul_wide` gives a product's two halves and `math.div_wide` the quotient and remainder of 128 bits by 64
- **`std.atomic`**: `load`, `store`, `exchange`, `compare_exchange`, `fetch_add`, `fetch_sub`, `fetch_and`, `fetch_or`, `fetch_xor`, `fence`, `spin_hint`
- **`std.cpu`**: `cpuid_into`, `xcr0`, `cycles` (`rdtsc`), `prefetch` (`prefetcht0`)

### The Processor a Program Needs
- Every program needs the x86-64-v3 instructions (AVX2, FMA, BMI1/2, LZCNT, MOVBE, F16C and those beneath them) and a system that keeps their registers. It asks before `main`: without them it writes what is missing to standard error (a `--gui` program shows it in a message box) and exits with 216. A DLL does not load (`ERROR_DLL_INIT_FAILED`). `--obj` code linked by another linker does not ask by itself: `cpu.can_run()` asks, called before any other Strata function.

---

## 7. Standard Library (`std`)

| Category | Modules |
| --- | --- |
| **Memory & Allocation** | `std.mem` (`Allocator` interface, `create`/`destroy` for one thing (`*T`), `alloc_array`/`free_array` for a row (`^T`), `HeapAllocator`/`mem.heap`, `PageAllocator`, `Arena`, `LocalAllocator`, `CoTaskAllocator`), `std.mmap`, `std.stack` (custom stack execution) |
| **Collections** | `std.vec` (`Vec[T]`), `std.map` (`StrMap[V]`, `HashMap[K, V]`), `std.set` (`StrSet`, `HashSet[K]`), `std.deque` (`Deque[T]`), `std.heap` (`Heap[T]`), `std.ring` (`RingBuf[T]`), `std.pool` (generational `Pool[T]`), `std.bitset` (`BitSet`), `std.buf` (`ByteBuf`) |
| **Algorithms & Iteration** | `std.iter` (`Iterator[T]`, `Variants[T]`), `std.algo`, `std.sort`, `std.hash` (FNV-1a, CRC32, xxHash64, MurmurHash3), `std.rand` (SplitMix64, XorShift64*, shuffle) |
| **Strings, Formatting & Parsing** | `std.str`, `std.utf8`, `std.fmt` (`StringBuilder`, checked formatting), `std.cli`, `std.path`, `std.log` |
| **Binary & Numerics** | `std.num` (numbers as text and back), `std.bin` (LE/BE reader/writer), `std.bitstream`, `std.bits`, `std.math`, `std.u128`, `std.simd`, `std.reflect` (`TypeInfo`, `Any`) |
| **Concurrency** | `std.sync` (threads, SRWLock mutex), `std.atomic`, `std.chan` (bounded MPMC `Chan[T]`), `std.spsc` (lock-free SPSC ring) |
| **OS, I/O & Networking (Win32)** | `std.io` (a console is given text, whatever its code page; a file or a pipe the bytes themselves), `std.fs`, `std.net` (TCP/UDP), `std.iocp` (IOCP event loop), `std.pipe` (Named Pipes), `std.proc` (child processes), `std.env`, `std.dynlib`, `std.time`, `std.date`, `std.term`, `std.clip`, `std.reg`, `std.sys`, `std.cpu` |
| **Testing & Tracing** | `std.testing`, `std.assertion` and `std.testrun` (what `assert` and the test runner use), `std.trace` |
| **Raw Windows Bindings** | `std.win32` (core kernel32/user32), `std.windows` (`std.windows.Win32.*`, generated from `windows-sys 0.61.2`) |

---

## 8. First-Party Kits (`kit`)

A linked kit has a reference of its own: what it holds, and what it expects of its caller. For the rest, each module opens with what it is for: `strata doc kit/<name>` lists a kit's modules, and `strata doc` on one of them writes out its interface.

| Kit | For | Modules |
| --- | --- | --- |
| [`kit.anim`](kit/anim/README.md) | clips, rigs, blending, skinning, inverse kinematics | `bake`, `blend`, `clip`, `ik`, `interchange`, `math`, `player`, `rig`, `root_motion`, `skin` |
| [`kit.audio`](kit/audio/README.md) | playback, decoding, mixing and capture (WASAPI) | `audio_buffer`, `bandlimit`, `channels`, `clock`, `convert`, `core`, `dataconv`, `decoder`, `device`, `effects`, `encoder`, `engine`, `filter`, `flac`, `gen`, `graph`, `graph_nodes`, `job`, `mixer`, `mp3`, `paged_buffer`, `resample`, `resource`, `ring`, `sample_stream`, `source`, `source_base`, `spatial`, `stream_pool`, `tween`, `util`, `wasapi`, `wav` |
| [`kit.camera`](kit/camera/README.md) | first-person camera stabilization | `baselines`, `clearance`, `interpolate`, `pogo_adapter`, `stabilize` |
| `kit.compress` | DEFLATE and its wrappers, LZ4, archives | `crc`, `deflate`, `gzip`, `huffman`, `lz`, `lz4`, `tar`, `zip` (ZIP archives: `open`, `read`, `extract`, `Writer`, ZIP64), `zlib` |
| `kit.crypto` | hashes, ciphers, signatures, tokens | `aes`, `blake2`, `chacha`, `ct`, `ed25519`, `hkdf`, `hmac`, `jwt`, `sha2`, `sha3`, `totp`, `x25519` |
| `kit.data` | text and binary formats | `asn1`, `cbor`, `codec`, `csv`, `ini`, `json`, `msgpack`, `pem`, `protobuf`, `spdx` (licence expressions: `parse`, `format`, `permits`, `license`), `spdx_data`, `toml`, `xml` |
| `kit.ds` | data structures and graph algorithms | `astar`, `bloom`, `btree`, `bvh`, `dijkstra`, `dsu`, `ecs`, `fenwick`, `flow`, `graph`, `intern`, `interval_tree`, `kdtree`, `lru`, `mpmc`, `quadtree`, `roaring`, `segtree`, `select` (the smallest few, the middle one or the one at any place, without sorting), `slotmap`, `trie`, `workdeque` |
| `kit.dsp` | insert effects, recording, time stretching | `alignment`, `capture`, `chain`, `edits`, `material`, `rack`, `recording`, `shift`, `space`, `vocoder`, `warp` |
| `kit.fs` | safe saving and watching folders | `save`, `watch` (a folder's changes as they happen: `open`, `Watcher.wait`, `stop`, `close`) |
| [`kit.input`](kit/input/README.md) | actions, bindings, gamepads | `gamepad`, `labels`, `router`, `window_adapter`, `xinput` |
| [`kit.jobs`](kit/jobs/README.md) | job runtime, parallel algorithms, thread pool | `parallel`, `pool`, `runtime` |
| `kit.math` | large and fixed-point numbers, geometry, statistics, special functions | `bigint`, `complex`, `dual` (a number carried with its slope in each of `N` variables, through arithmetic and `std.math`'s functions: `slope(f, x)`, `gradient(f, at)`, and `root(f, lo, hi)` by Newton's steps), `fixed` (Q32.32 fixed point: exact sums, `mul`/`div`/`sqrt` rounded to the nearest step, `sin`/`cos`/`tan`/`atan2` in integers by CORDIC, `to_text`/`parse`), `geom`, `growth` (`classify`, `at_most`: how measured cost grows with size), `linalg` (`Vec2`/`Vec3`/`Vec4`/`Mat4`), `modular` (exact arithmetic to a `u64` modulus: `Modulus.of(m)` with `add`, `sub`, `mul`, `pow`, `inverse`; `is_prime(n)` for any `u64`; `bezout(a, b)`, the greatest common divisor with what makes it), `special` (the functions `std` leaves out, for `f32` and `f64`, each within the ulps its comment gives: `erf`, `erfc`, `erf_inv`, `erfc_inv`, `gamma`, `lgamma`, `beta`, `normal_cdf`, `normal_quantile`), `spline` (curves in any number of dimensions: `quadratic`, `cubic`, `hermite`, `through`, and a `Spline` through a list of points, each with `at`, `tangent`, `length` and `place`, which gives steady speed), `stats`, `ulp` (how far apart two floats are counted in floats: `within(a, b, 1)`, and a function's worst and average error over a range) |
| `kit.media` | image and sound files | `bmp`, `hdr`, `image`, `jpeg`, `mip`, `png`, `qoi`, `wav` |
| [`kit.music`](kit/music/README.md) | scores, sequencing, mixing, adaptive music | `adaptive`, `arrangement`, `bass_bus`, `bounce`, `conductor`, `cuts`, `edit`, `focus`, `freeze`, `gen`, `harmony`, `input`, `media`, `midi`, `mix`, `ostinato`, `performance`, `phrase`, `player`, `production`, `project`, `resample`, `score`, `sequencer`, `session`, `timeline`, `transport` |
| [`kit.nav`](kit/nav/README.md) | navigation meshes, planning, crowds | `bake`, `crowd`, `dynamic`, `field`, `follow`, `freight_scene`, `links`, `mesh`, `plan`, `query`, `raster`, `types` |
| `kit.net` | protocols over a stream | `dns`, `http`, `https`, `url`, `ws` |
| [`kit.openpbr`](kit/openpbr/README.md) | OpenPBR materials on the CPU | `bsdf`, `color`, `energy`, `ggx_table`, `io`, `paint`, `render`, `surface`, `texture` |
| [`kit.physics`](kit/physics/README.md) | kinematic bodies, meshes, a character mover | `broadphase`, `mesh`, `pogo`, `world` |
| `kit.pixelbuffer` | a window's pixels | `buffer` (`Pixels`, `PixelBuffer`), `presenter` |
| [`kit.procgen`](kit/procgen/README.md) | noise, sampling, heightmaps | `heightmap`, `noise`, `sample` |
| [`kit.random`](kit/random/README.md) | keyed randomness and fair draws | `bag`, `feel`, `key`, `pick`, `stream` |
| `kit.sfx` | playable sound events | `event`, `routing`, `speed`, `world` |
| [`kit.synth`](kit/synth/README.md) | synthesizers, samplers, instruments | `archive`, `assets`, `bank`, `catalog`, `club`, `control`, `core`, `deep`, `design`, `drums`, `engines`, `factory`, `fm`, `fx`, `granular`, `graph`, `induction`, `instrument`, `instrument_model`, `mapping`, `modes`, `motion`, `parameters`, `patch`, `patch_io`, `percussion`, `performer`, `phonetics`, `sample_data`, `sample_map`, `sampler`, `saw_drive`, `sfx`, `source`, `stack`, `studio`, `sub_voice`, `terminal_sfx`, `timbre`, `values`, `voice` |
| `kit.testing` | property-based tests; timing a function, and which of two is faster | `bench`, `prop` |
| `kit.text` | fonts, layout, editing, parsing | `atlas`, `blocks`, `case`, `cmap`, `diff`, `edit`, `font`, `fontbook`, `fuzzy`, `game`, `glob`, `glyph`, `grapheme`, `grapheme_data`, `label`, `lex`, `lines`, `markdown`, `paragraph`, `regex`, `rope`, `runs`, `semver`, `slug`, `slug_gdi`, `storage`, `table`, `typography`, `uuid` |
| [`kit.texture`](kit/texture/README.md) | procedural textures and their files | `bake`, `bc3`, `blocks`, `pages`, `paint`, `recipe`, `stream` |
| `kit.time` | time zones | `zone` |
| [`kit.ui`](kit/ui/README.md) | desktop controls and game screens | `anim`, `chrome`, `controls`, `controls_rt`, `draw`, `input`, `l10n`, `label_adapter`, `layout`, `number`, `outline`, `replay`, `runtime`, `style`, `template`, `textarea`, `textfield`, `textinput`, `virtual`, `widgets`, `window_adapter`, `workbench` |
| `kit.vector` | paths, rasterizing, SVG | `cache`, `fixtures`, `paint`, `path`, `raster`, `svg`, `svg_path`, `tess` |
| [`kit.vk`](kit/vk/README.md) | Vulkan bindings | `api`, `dispatch`, `loader` |
| `kit.window` | windows and their events | `app`, `clipboard`, `event`, `frame`, `icon`, `ime`, `keys`, `paint`, `raw_mouse`, `run`, `sys` |

---

## 9. Project Manifest (`strata.toml`)

A manifest contains `[package]`, `[dependencies]`, `[workspace]`, or a combination:
- **`[package]`**: `name`, `version`, `kind` (`"exe"` | `"gui"` | `"dll"` | `"kit"` | `"megakit"`: a workspace of kits released as one, its members' modules `kit.<megakit>.<member>.<module>`, a member giving no version or dependencies of its own), `entry` (programs only), `stack` (optional thread stack size in bytes, programs only), `license` (an SPDX expression, `"MIT OR Apache-2.0"`)
- **`[dependencies]`**: `kit_name = "exact_version"`; a megakit whole (`demo = "1.0"`) or one member and what it imports (`"demo.render" = "1.0"`)
- **`[dev-dependencies]`**: `kit_name = "../folder/of/the/kit"`, a kit used from its folder while neither is released; such a package is not installed or packed
- **`[workspace]`**: `members = ["dir1", "dir2"]`
- **`[rails]`**: rails' settings (§12): `licenses`, the licences accepted in the kits used; a check moved to another level (`memory = "moderate"`); `seeds` and `full-seeds`

---

## 10. CLI & Tooling (`strata`)

All commands accept `--quiet` / `-q`.

| Command | Purpose |
| --- | --- |
| `strata new <name> [--kit \| --megakit]` | Scaffold a program, a kit, or a megakit with a member `core` |
| `strata build [file.str] [-o <out>] [--gui] [--dll] [--obj] [--debug] [--stack <size>] [-p <member>]` | Compile to PE32+ exe/gui/dll or COFF `.obj`; `--debug` enables runtime checks |
| `strata run [file.str] [--debug] [--stack <size>] [-p <member>] [-- args...]` | Build and execute |
| `strata test [file.str] [name] [--debug \| --both] [--list] [--json] [--update] [--no-cache] [--timeout <s>] [--mutant <n>] [--stack <size>] [-p <member>]` | Run `test "..."` blocks, or those whose name contains `name`: a failure or crash is one test's and the rest run; a test using a module `var` or expecting a stop runs alone; files in parallel |
| `strata check [file.str] [--json] [-p <member>]` | Typecheck without codegen |
| `-` as the file of `build`, `run`, `test`, `check` | Source from standard input, as `stdin.str` here (`build -` needs `-o`) |
| `strata kit install [folder] \| pack [folder] \| list [-o <out>]` | Manage installed kits: a megakit is packed and installed whole, its members' imports recorded, and `list` shows its members |
| `strata where` | Show toolchain, kit store, and project paths |
| `strata fmt [file.str \| folder] [--write\|-w] [--check]` | Format source canonically: one file, every `.str` file under a folder, or under the folder it is run in. A call's arguments, a record's or an array's values and a function's parameters that would end past 100 columns go one to a line (an array of short values as many to a line as fit), and a comment among them keeps its place. `--check` names each file that needs formatting and fails if any does |
| `strata lint [file.str \| folder]` | Check and emit hints: `redundant_snode`, `redundant_cast`, `catch_is_try` |
| `strata doc <file.str \| folder> [--all] [-o <out.md>] [--into <file.md>]` | Generate Markdown API docs |
| `strata bench <file.str> [--runs <n>]` | Measure binary size and run time over `n` runs |
| `strata lsp [--lint]` | Language Server Protocol server (diagnostics, hover, definition, references, completion, signature help, inlay hints, document symbols, formatting, rename, code actions). Its diagnostics are what `strata check` finds, the tests included: a syntax error as the edit makes it; type errors, undefined names, escapes and warnings once the edits pause for 150 ms, checked on a thread of its own with the open documents' unsaved text, so requests are answered meanwhile and a check an edit overtakes is not shown. An error in a file that is not open is shown in that file. A document none of whose program's files changed is not checked again. Hover, definition and completion answer from the last check that found no error: a local's type and declaration, a function's whole signature, a method or field by what its receiver is (in whichever file declares it, `std` included), an item of the module a `use` names, and after `v.` the fields and methods of what `v` is; inlay hints go by syntax. `--lint` adds `strata lint`'s hints and their quick fixes |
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
| `testing.out(s)`, `outln(s)`, `out_i64(n)`, `outln_i64(n)`, `printed() -> str`, `same_text(a, b)` | What a test gathers to compare instead of printing: one buffer, emptied as each test begins. |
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
- A test that passed is not run again while its program and what it read are unchanged; it is reported `ok (cached)`, before the tests that run. Only passes are kept. What it read is its fixtures, each file it read through `fs.read_file`, `fs.copy_file` or `mmap.open`, and each environment variable it asked `env.get` for; the clock and the network are not followed.
- A program no run has used for fourteen days is removed from the cache, looked for once a day.
- A kit builds to no file, so that it was checked is recorded beside the test cache (`strata-check-cache`): `strata build` with nothing changed says a kit is up to date and does not check it again.
- The runner holds a test program in a Windows job: what a test started ends with it.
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

---

## 12. Rails (`strata rails`)

`strata rails [level] [--check...] [file.str] [options] [-- program arguments]` starts
`strata-rails.exe`, released with the compiler and locked to its build. With no file it checks the
project in the current folder: each of its files with tests (its entry file if none has). With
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

A level runs its checks over the tests of a file that has them. `memory` and `threads` run on the
compiled engine, their checks compiled into the program (many times faster than the interpreter,
and less exact: a pointer straying into another live block, the stack, where a leaked block was
made and the orders a run did not take are the exact engine's); `full`, `--exact`, `--seed` and `--exhaustive` run them on the
exact engine, an interpreter that also tries threads in orders of its choosing.

| Check | What it finds |
| --- | --- |
| `--memory` | the program in an interpreter: each load, store and free against a live block, bytes read before written, leaks |
| `--threads` | `memory` with threads in orders from seeds: races (happens-before), lock-order cycles, deadlocks |
| `--native` | the real program on rails' own `std`: guard pages, freed blocks kept unmapped, handles and locks checked |
| `--static` | without running: a must-free value dropped, a lock copied, shared state unguarded, a `panic` a test reaches; hints |
| `--audit` | coverage by module, the build made twice, a kit's `up` declarations against an installed version, dependencies, licences, the stack |
| `--mutate` | small changes to the code (`<` to `<=`, `+` to `-`, a condition turned round) no test notices |

| Option | |
| --- | --- |
| `--test [name]` | the file's tests, or those whose name holds `name`, a result each |
| `--json` | the report for tools |
| `--exact` | `memory` and `threads` on the exact engine, the interpreter, as `full` runs them |
| `--native-calls` | a foreign call with no shim made for real, the memory handed to it unchecked from then on |
| `--isolate` | no environment, an empty file system in memory and a fixed clock |
| `--strict` | every integer-to-pointer cast refused |
| `--seeds <n>`, `--seed <n>`, `--exhaustive` | how many thread orders `threads` tries; the one order to replay; every order |
| `--max-memory <GB>` | the most memory rails takes for one run (half the machine's when not given) |
| `--deny-findings` | exit code 3 when anything was found: a finding or a leak, a test that failed, a mutant no test noticed |
| `--against <version>` | the installed version of a kit whose interface `audit` compares it with |

### What each check does

A check that finds something stops that program or test where it found it, and reports what it
did, the stack, and the command that replays it; what it could not check is reported apart.

- **`memory`**, on the compiled engine: the program built on rails' own `std` with a pass that
  checks each load, store, copy and zeroing against a shadow of the heap. A byte outside a live
  block, after its free, or read before it was written stops it, as does a block freed twice, at
  another size, or an address no block starts at. `std.mem`'s copies and Windows' and C's are
  checked where they are called, the written bytes going with the copy; a block handed to other
  foreign code counts as written after it. A freed block waits in a 64 MiB quarantine before its
  room is used again. Where the program's `main` returns, each block never freed is reported by
  its size, and the replay of that run asks for the exact engine, which says where it was made
  (keeping that for every block would cost this engine half a microsecond an allocation). On the exact engine, an interpreter of the checked program: every load and
  store against a live block and its bounds; a pointer made from an integer must land in a live
  block (`--strict` refuses every such cast); a `bool` or a choice is checked when loaded; `free`
  must give back the size and alignment it was made with; at exit every block not freed is a leak,
  with where it was made. Foreign calls go through shims of what `std` calls, any other stopping
  with its name unless `--native-calls` makes it for real (the memory handed over then unchecked);
  `--isolate` gives no environment, an empty file system in memory and a fixed clock. Rails takes
  at most half the machine's memory, or `--max-memory`.
- **`threads`**, on the compiled engine, as ThreadSanitizer: each thread started through `std.sync`
  keeps a vector clock; locks, condition variables, events, threads started and joined, Windows'
  own locks, events and waits, and atomics in the order they ask for, release and acquire them;
  each 8 bytes of the heap and of the program's writable data keep their last write and read, and
  an access no earlier one of another thread is ordered before is a race. On the exact engine:
  threads run in turn and then in orders from seeds (`--seeds`, 8 when not given), biased toward
  few preemptions (PCT), or every order up to 2000 (`--exhaustive`), each replayed by `--seed n`;
  a race by happens-before, a cycle in the order locks are taken even when the run did not
  deadlock, and a run where every thread waits.
- **`native`**: the real program on rails' own `std`: each heap block against a guard page, freed
  blocks held unmapped (the last 8192); a lock released by a thread that does not hold it, taken
  again by the one that does, waited on without it, or taken in a cycle of order; a handle closed
  when it is not open, a thread waited on after its handle was closed, and the handles `std`
  opened that a test leaves open.
- **`static`**, with nothing run: findings for a value of a must-free type (one with `free`,
  `destroy` or `uninit`, or only `close`; a generic type that declares one is must-free in every
  instance, whether or not the program frees any) some path drops, a lock copied by value, a module-level
  `var` written from code a thread starts in and read elsewhere with no lock or atomic, and a
  `panic` a test expecting one reaches; hints for an `as` that may cut a value short, a local
  hiding another, and integer-to-pointer arithmetic; and, per module, the casts, the pointer
  arithmetic and the foreign calls no check covers.
- **`audit`**: each module's statements no test reached, by line; the build made twice and the
  bytes compared; a kit's `up` declarations, as `strata fmt` writes them, against an installed
  version (`--against`, or the only other one): one removed or changed is a breaking change; each
  dependency with its version, one used from its folder a finding; the project's and each kit's
  `license` checked against `[rails] licenses`; the compiler's warnings that a function takes a
  quarter of the stack or more.
- **`mutate`**: the program's own code changed after type checking (`<` and `<=`, `>` and `>=`,
  `==` and `!=`, `+` and `-`, `*` into `+`, a whole number into one more, a condition turned round),
  every change built into one program behind a switch chosen as it starts; the tests run once,
  recording the points each reaches, then each change against only those tests, with a time limit a
  few times theirs. A change no test notices is reported by file, line and change, and one no test
  reaches apart; the compiler's own arithmetic for `a[i]` and `a[lo..hi]`, and `--debug`'s own
  checks, are not changed.

A project's manifest adjusts rails in `[rails]`, each setting text:

| Setting | |
| --- | --- |
| `licenses = "MIT OR Apache-2.0"` | the licences accepted in the kits used, an SPDX expression `audit` checks each kit's `license` against |
| `memory = "moderate"` | a check moved to another level (any check's name, any level) |
| `seeds = "20"` | the thread orders the exact engine tries, given `--exact` |
| `full-seeds = "500"` | those `full` tries beyond the first 2000 of every order |
