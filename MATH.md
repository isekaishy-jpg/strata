# Strata's Math: the System, Its Speed, and What Must Change

A design, written with the user on 2026-12-18 and 19, for the whole of Strata's math: what a
program is promised, everything that has to be done for it to be fast, and every place that has to
change. It follows the work of Wave 59 (ROADMAP.md, M353 to M356), which made `std.math` accurate
and the same on every machine, and the measurements taken since (`PERFORMANCE.md`, entries 49 and
57 to 60). The document that designed Wave 59, `STD_MATH_NET_FILES.md`, is gone: what it said of
math is here ("What came before", below), and what it said of networking, files and the system is
in `STD_NET_FILES.md`. Strata is an alpha with no users beyond its authors, so this design breaks
what it needs to; kits and programs are surveyed and mended after it is built.

It is in three parts, then the decisions taken, what is still to design, the order of the work,
and what was checked and what was not. It is in ROADMAP.md as Waves 62 to 69, M363 to M396
(2026-12-19), built before Waves 60 and 61.

## What it is for, in order

1. **Run time.** As fast as it can be made, with room left for being right and being easy to use.
2. **The size of the program,** in balance with its speed.
3. **The time to build,** for a whole program of up to a million lines, built from nothing each
   time.
4. **Easy to reason about.** Where every language does a thing one way, Strata does it that way,
   if it fits Strata: a reader, or a model, arriving from another language guesses right.

Variations are asked for by name. The default is the common case.

## What came before, and what is done again

Wave 59 (2026-12-17) built Strata's math once. This design keeps what it found and does part of
its work again, now that the whole is designed.

**What was there before it** (Strata 1.8.0 against `msvcrt.dll`, 4,000 arguments a function, the
exact values worked to 80 digits):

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

**What Wave 59 built, and stays:**

- the promise in SPEC.md, and the rules that keep it;
- a digest of every function's results, the same in an optimized build, a `--debug` one and when
  worked out while compiling, and a test that the compiler writes no fused and no approximate
  instruction;
- every function within 1 ulp: `exp`, `ln` and `pow` from tables worked out when compiling,
  `sin` and `cos` brought under 1 ulp, the `f32` functions worked in `f64`; C's Annex F for the
  special values;
- `tools/math_ulp.py`, which measures each function against exact arithmetic;
- the functions that were missing (the inverse and hyperbolic ones, `exp2`, `log2`, `hypot`, the
  parts and classes of a float, `lerp`) and the whole-number ones (`sat_add`, `div_floor`,
  `isqrt`, `mul_wide`);
- fixed-point numbers, in `kit/math/fixed.str`.

**What this design does again:**

| Wave 59 | Now | Decision |
| --- | --- | --- |
| Two doubles carried through each accurate function, to reach 0.50 ulp | One double, about 0.51 ulp, at several times the speed | 5 |
| "No fusing": the library used no fused multiply-add | Operators are still never fused; the library may call `math.fma` by name | 36 |
| A name for each type (`sin_f32`, `pow_f64`, `INF_F32`) | One name for each operation, and constants that take their type where used | 8, 46, 48 |
| `min`, `max` and `clamp` give their second argument for a NaN | A NaN goes through | 8 |
| "Every function keeps its name and what it does" | Breaking is allowed | 8 |
| `fast_` forms beside the accurate ones, sixteen of them | Each kept only where it is measured faster | 53 |
| "`std.cpu` may pick a path for speed elsewhere" | Nothing in `std` picks a path: one set of instructions | 12, 38 |
| Built-ins of the compiler's with `std` wrapped round them | Functions of `std` with their bodies, and an instruction in their place | 22, 60 |

So the digests, changed once when Wave 59 made the functions accurate, change once more, in
step 13.

**Why results may change between versions** (its decision 3, as the user changed it on
2026-12-18): frozen for ever, as Java's `StrictMath` is, would have kept a 3-ulp `exp` and would
now keep functions several times slower than they need be. A program that compares results
across versions (a recorded replay) builds with the version it recorded with, or reads the
Progress Log.

---

## Part 1: The math system

### The numbers

- `f64` and `f32` are IEEE 754's binary64 and binary32.
- `+`, `-`, `*`, `/`, the square root and the conversions give the exact result rounded to the
  nearest, ties to even. An `f32` is rounded to single precision at every step.
- There is one rounding, to the nearest. No mode changes it and no flag records what happened.
- Very small numbers (subnormals) are worked out exactly; nothing flushes them to zero.

### Arithmetic is done as written

- The compiler never regroups floating-point arithmetic (`a + b + c` is `(a + b) + c`), never
  fuses `a * b + c` into one operation, and never uses an approximate instruction (`rcpss`,
  `rsqrtss` and their kin, whose results differ between Intel's and AMD's processors).
- An expression's parts are worked out left to right, as written: operands, arguments, a record's
  values in the order written, an index before the value stored. The compiler does this today;
  this makes it a promise.
- The compiler may do anything that leaves every bit as it was: read a constant from memory, keep
  a value in a register, work a pure call out when compiling, work a repeated calculation out
  once, move one that does not change out of a loop, and work on several items of a slice at a
  time where no item meets another.

### The same bits everywhere

- Every floating-point operation and every function of `std.math` gives the same bits on every
  machine Strata builds for, in an optimized build and a `--debug` one, and when worked out while
  compiling.
- **True to itself in each version.** From one version of Strata to the next a function's results
  may change, to make it more accurate or faster, each change named in ROADMAP.md's Progress Log.
  In every version it is the same on every machine and within the accuracy its documentation
  gives.
- **No function chooses its code by the processor it runs on** for a floating-point result. Which
  instructions a build may use is a property of the target it was built for.
- **No function calls the C runtime or the system for a floating-point result,** whose answers
  differ from one version to the next. Every function of `std.math` is written in Strata.
- **What is not deterministic or not portable says so.** Anything in `std` whose result is not the
  same on every machine, or that does not run on every machine Strata builds for, says so in its
  documentation comment.
- **The portable form exists.** Beside each such thing is a form that is deterministic and runs
  everywhere, even while Strata builds for one target only. Nothing in `std` needs more than the
  set of instructions below.

### The processors a program runs on

- **One build, one set of instructions.** Strata has one optimized build and `--debug` beside it,
  with no levels and no option that names a processor (`src/cli/build.rs`, `src/driver.rs`). The
  compiler assumes one set of instructions, and every program needs a processor that has it.
- **On x86-64 the set is the level named x86-64-v3:** AVX and AVX2, the fused multiply-add (FMA),
  BMI1 and BMI2, LZCNT, MOVBE and F16C, with SSE4.2 and POPCNT beneath them. Go, GCC, Clang and
  Red Hat use the same name for the same set.
- **Which processors:** Intel's Core line since 2013; AMD in some processors since 2015 and in all
  of Ryzen (2017). Intel's budget lines went without it for longer: desktop Pentium and Celeron
  until about 2022 (a Pentium Gold G6400 of 2020 stops at SSE4.2), the low-power Celeron and
  Pentium Silver until about 2023 (a Celeron N5100 of 2021 stops at SSE4.2). An x64 program on
  Windows on Arm needs Windows 11 24H2 with its updates of late 2025. REFERENCE.md says this by
  year, checked against the makers' pages when it is written.
- **Chosen for speed, by the user on 2026-12-19,** knowing what it leaves out: about one gaming
  PC in twenty by Steam's survey, and more among cheap laptops. Strata looks forward: the oldest
  processors it builds for are about the generation it is developed on.
- **A program on a processor without the set says so and stops.** The first thing a program does
  is ask the processor, in instructions every 64-bit processor has. Lacking any part of the set,
  or on a system that does not keep the wide registers, it writes one line to standard error (a
  windowed program shows a message), names what is missing, and ends with a code of its own. It
  never reaches an instruction the processor does not know. A DLL refuses to load. An object
  file another linker links cannot check for itself: `std.cpu` has the same check as a function,
  for the program that links it to call.
- **The check chooses nothing.** No code is picked by the processor; a program runs as built or
  does not run.
- **The set may rise in a later version, and changes no result.** Every intrinsic gives the bits
  its Strata body gives, so the set decides speed and where a program runs, never an answer.
  Each change is named in ROADMAP.md's Progress Log and in REFERENCE.md.
- **Another target has its own set,** chosen to have what this one has for math: the fused
  multiply-add, the rounding instructions and registers of 128 bits or more. Every 64-bit Arm
  processor has them.

### NaN

- A NaN is one value. Which bits a NaN has is not part of what a float is: IEEE 754 leaves it
  open, and processors differ (an x86 gives the first operand's, and a NaN with its sign set for
  `0.0 / 0.0`; Arm and RISC-V give others).
- Wherever `std` shows a float's bits as data, a NaN is the one fixed NaN,
  `0x7FF8_0000_0000_0000` (`0x7FC0_0000` for `f32`): the bits of a float as a whole number,
  hashing, and writing a float out. An operation's own result is not
  forced to it, which would cost all float code; a float copied as bytes through a pointer is
  outside the rule, and the functions that do that say so.
- A NaN equals nothing, itself included, as now, and no less inside a record or an array: `==` on
  them, and `reflect.eq`, compare floats by their value (tried: two records alike but for a NaN
  in each are not equal, and `0.0` equals `-0.0`). So a hash takes `-0.0` as `0.0` too.
- Java does the same at the same place: `Double.doubleToLongBits` gives `0x7ff8000000000000` for
  every NaN, with a raw form beside it that does not.

### Constants

- **A constant with a name and no type written takes its type where it is used,** as a literal
  does: `let PI = 3.14159...` is an `f32` beside an `f32` and an `f64` beside an `f64`, and
  `let N = 10` a whole number of whatever type meets it. With nothing to say, a float is an `f64`
  and a whole number an `i64`. Arithmetic on such constants gives another. A constant with its
  type written (`let PI: f64 = ...`) is of that type, and a `var` always has one.
- It is what Go, Odin and Zig do. Today `r * math.PI` is refused where `r` is an `f32`, and
  `a + N` where `a` is an `i32`; with one name for each function, a constant would be the last
  place `f32` code has to say so.
- It is a rule of the language, for every module, not of `std.math`.
- **A limit that differs by type is a function of the type:** `math.max_of[T]()`,
  `math.min_of[T]()`, `math.epsilon[T]()`, `math.min_positive[T]()`, for floats as for whole
  numbers (the first two are there today, unexported, for whole numbers). `INF` and `NAN` are
  constants like the others. `INF_F32`, `NAN_F32`, `EPSILON_F32`, `MAX_F32` and
  `MIN_POSITIVE_F32` go.

### Conversions

- A float to a whole number takes the value toward zero and stops at the type's limits: `1e30 as
  i64` is the largest `i64`, `-1.5 as u64` is 0, `300.7 as u8` is 255, and a NaN gives 0. The
  compiler does this today, the same in every build; it is to be stated.
- A whole number to a float, and an `f64` to an `f32`, give the nearest.
- A float to text and back is exact (`std.num`): the shortest text that reads back as the float.
- A fixed array of numbers is cast to one of the same length and another number type, each
  element as the number would be: `v as [3]f64`. Today it is refused.

### The default functions

What `math.sin(x)` means with nothing more said:

- **Within 1 ulp** of the exact result, for every argument. It is the accuracy good libraries
  hold to and what a reader expects.
- **The special values of C's Annex F** (`pow(1, NaN)` is 1, `atan2(±0, -0)` is ±π), which the
  results of every other language agree with.
- **What programs lean on without saying so:** a result in the function's range (`sin` and `cos`
  never outside -1 to 1), the symmetry the function has (`sin(-x)` is `-sin(x)`), and the exact
  result where it is a float (`exp(0.0)` is 1). Every default function promises these three. That
  a rising function never falls is promised only where a function's documentation says so: it is
  hard to hold at 1 ulp.
- **One algorithm for each function,** which is what the function is: written once, with no
  branch on its argument's value in the part that does the work, so that it is the same
  operations, at full speed, on every target, for one value or for a slice. It may call
  `math.fma`, the fused multiply-add, which every target's set has and which is exact; an
  operator is never fused for it.
- **One name for one operation.** `math.sin(x)`, `math.abs(x)`, `math.min(a, b)`, `math.pow(x, y)`
  for `f32` and `f64` alike, the type choosing as it does for the checked arithmetic. `sin_f32`,
  `abs_f64`, `pow_f64` and their kin go.
- **For whole numbers too, where it is the same operation:** `abs`, `min`, `max`, `clamp`, `sign`
  and `compare` take any number type, and `abs_i64`, `min_i64`, `max_i64` and `clamp_i64` go.
  Nothing they work out changes: `abs` of the lowest value does what `-x` does. A generic function
  given a literal takes the other argument's type today (`max(x, 0.0)` for an `f32`, `max(i, 0)`
  for an `i32`), so this needs nothing from the language.
- **A whole number raised to a power is `ipow`,** beside `isqrt` and `ilog2`, for any
  whole-number type. It is not `pow`: `pow(2.0, -1.0)` is a half, and under one name `pow(2, -1)`
  would be another thing by the way its numbers were written. A negative power stops the program,
  as `isqrt` of a negative number does; `pow_i64` gives 1 for one today.
- **`lerp` keeps what it promises** (each end exact, never falling back as `t` rises, never outside
  the two ends) and is written with choices in place of its four branches. Tried on 120,000
  cases: `a + t * (b - a)` misses `b` in 3%; two fused multiply-adds reach both ends and fall
  back in 6%. No single expression keeps all three.
- **An `f32` function is worked out in `f64` and rounded once,** which gives the nearest `f32` for
  all but rare arguments.
- **A NaN goes through `min`, `max` and `clamp`,** whichever argument it is, and `-0.0` is below
  `0.0`: IEEE 754-2019's `minimum` and `maximum`, as Java, Go, JavaScript and WebAssembly have
  them. Today they give their second argument.

### Variations, by name

- **`fast_`**: less accurate and faster, each saying its error, the range it holds it in, and
  which of the properties above it keeps. The same bits everywhere, like everything else.
- **`cr_`**: the correctly rounded result, the one nearest the exact value, for a program that
  needs the answer no version can move. Not built now; the names are kept for it (C23 reserves
  them).
- **Wide forms for slices** that give up accuracy for width (an `f32` function worked out in
  `f32`, eight at a time), named and documented as such.
- **A variation earns its name by measurement.** A `fast_` function that is not faster than the
  default it stands beside is taken out. Sixteen exist today, slower than the C runtime's
  accurate functions; each is measured when the library is rewritten.

### What `std` gains

Compared on 2026-12-19 with C23, Rust, Go, Zig, Odin and WGSL: what a reader arriving from one
of them looks for and does not find.

**Added, each with the one meaning it has everywhere:**

| Name | What it is |
| --- | --- |
| `math.round_even` | To the nearest, a tie to the even one. `math.round` stays a tie away from zero, as C's, Rust's, Go's and Zig's is (WGSL's `round` and WebAssembly's `nearest` are the even one) |
| `math.to_radians`, `math.to_degrees` | An angle from one measure to the other |
| `math.modf` | The whole part and the part after the point, together, each with the argument's sign |
| `math.sin_cos` | Both of one angle, each the bits its own function gives |
| `math.next_up`, `math.next_down` | The float next above and next below |
| `math.mod_floor` for floats | The remainder with the divisor's sign, the nearest float to it. It is not always exact as `fmod` is, and for a tiny dividend of the other sign it is the divisor itself (`mod_floor(-1e-20, 1.0)` is 1.0), as Python's `%` and Rust's `rem_euclid` are. `fmod` keeps the dividend's sign |
| `math.lcm` | Beside `gcd` |
| `math.sign` | -1, 0 or 1 for any number type. A float zero gives itself, with its sign; a NaN gives a NaN. As the shading languages, Zig, Julia and JavaScript; Rust's gives 1 for zero |
| `math.compare` | Negative, zero or positive as the first is less, equal or greater: what `std.sort` takes, for any number type, so that `sort.quicksort(xs, math.compare)` needs nothing written. For floats it is an order of every value: `-0.0` before `0.0`, and a NaN after everything, as one value. Java's `Double.compare` is this order exactly; Rust's `total_cmp` is IEEE's, which puts a NaN first or last by its sign |
| `math.min_num`, `math.max_num` | The lesser and the greater passing over a NaN: IEEE 754-2019's `minimumNumber` and `maximumNumber`, what C's `fmin`, Rust's `min` and Zig's `@min` do. `min` and `max` carry a NaN through, as Java's, Go's, JavaScript's and WebAssembly's do and Rust's `minimum` (each read in its reference) |
| `math.SQRT2`, `math.LN10`, `math.LOG2E`, `math.LOG10E` | Constants |
| `bits.reverse`, `bits.is_pow2` | A number's bits end to end; whether it is a power of two |
| `math.lt`, `le`, `gt`, `ge`, `eq`, `ne` | Two arrays compared element by element, giving a `[N]bool` |
| `math.select` | One of two values by a condition with no branch, for a number by a `bool` and for arrays by a `[N]bool` |
| `math.any`, `math.all`, `bits.mask` | Whether any element of a `[N]bool` holds, whether all do, and a bit for each |
| `math.min_element`, `math.max_element`, `math.min_index`, `math.max_index` | The least and the greatest element of an array of numbers, and the place of the first such, by the rule `min` and `max` keep for a NaN. `std.vmath` has them for slices |

**A variation:** `math.fast_powi(x, n)`, a float raised to a whole number by squaring and
multiplying, in a fixed order, so the same bits everywhere. Its comment gives its error: within
`n - 1` ulp for a positive `n` where no step leaves the normal range (measured at about three
quarters of that: 1.3 ulp for a cube, 5.0 for an eighth power, 75 for a hundredth); a negative `n`
is one division more. `math.pow(x, 3.0)` is the accurate one, within 1 ulp as every default
function is.

**Mended:**

- **The counts of bits take any whole-number type** and count in its width. Today `popcnt`,
  `ctz` and `clz` take a `u64` and refuse a `u32`; cast, it gives a `clz` 32 too large.
- **One home for bits,** `std.bits`: the counts move there from `std.math`, beside the rotations,
  as Go's `math/bits` and C++'s `<bit>` have them, with `next_pow2`, `ilog2` and the building
  blocks for carries, the wide product and the turned-round bytes.
- **`gcd` and `lcm` take any whole-number type,** as `checked_add` does.

**Not added,** being one thing said twice or a meaning that is not agreed:

- A float to a whole-number power under the default's rule: it is `math.pow`.
- The square of a vector's length: it is `math.dot(v, v)`. (`distance` stays, though it is
  `norm(a - b)`: every shading language has it.)
- `fract`: the shading languages take it from the floor and Rust from zero. `modf` has no such
  doubt.

**Left to kits, on purpose:** the error and gamma functions; `step`, `smoothstep`, `reflect` and
`refract`; quaternions and the matrices that move and turn; complex numbers. (A comparison of arrays
element by element was on this list. A kit cannot have it at speed, being an instruction of the
compiler's; it is in the table above.)

### Vectors: arithmetic on fixed arrays, and names for their elements

A vector is a fixed array of numbers. Nothing new is added to hold one: `[3]f32` is a point,
`[4]u8` a colour, `[2]i64` a place on a grid, laid out, passed to foreign code, printed, hashed
and compared as arrays already are.

**Arithmetic, element by element.**

- `+`, `-`, `*`, `/` and unary `-`, and for whole numbers `%`, the wrapping forms (`+%`, `-%`,
  `*%`) and the bitwise operators, and each with `=` after it, work on two fixed arrays of the
  same length and the same number type, each element with the one in its place:
  `[1.0, 2.0] * [3.0, 4.0]` is `[3.0, 8.0]`.
- A single number on either side stands for an array of it: `v * 2.0`, `2.0 * v`, `p + v * dt`.
- An operator never combines elements in different places. What does is a function with a name:
  `dot`, `cross`, `norm`, `normalize`, and a matrix times a matrix or a vector.
- The operators are for arrays of numbers, not arrays of arrays. `m * n` on two matrices is
  refused, with a message that names `math.mul`: a reader of the shading languages, Odin or
  Julia expects the matrix product there, and element by element it would build and be wrong.
- `std.math`'s own functions take a fixed array as they take a number, an element at a time:
  `math.sin(v)`, `math.abs(v)`, `math.min(a, b)`, a single number standing for an array of it.
  Which ones: every function of `std.math` whose arguments are all of one number type and whose
  result is that type or a `bool` (`is_nan(v)` gives a `[N]bool`, as a comparison does). One
  that gives two results (`modf`, `frexp`) or takes another type beside (`ldexp`, `fast_powi`)
  is called for one element at a time. It is a rule of
  the language, as the operators are: no body could be written for it. A program's own functions
  are not spread over arrays, which would hide a loop in a call.
- Each element follows the rules of its type: the same bits everywhere for floats; for whole
  numbers, wrapping in an optimized build and the stop of a `--debug` one, a division by zero
  stopped as it is for one number.
- `==` and `!=` compare the whole arrays and give one `bool`, as now. `<`, `<=`, `>` and `>=` are
  not defined on arrays.
- **Element by element, a comparison has a name:** `math.lt(a, b)`, `le`, `gt`, `ge`, `eq` and
  `ne`, on two fixed arrays of one number type or an array and a number, give a `[N]bool`. Not
  operators: `==` gives one `bool`, and an operator beside it that gave an array would be guessed
  wrong; the shading languages and NumPy name theirs too. Each element is compared as two numbers
  are: a NaN is less than, greater than and equal to nothing, and unequal to everything.
- **What a `[N]bool` is used by:** `math.select(c, a, b)`, each element from `a` where `c` holds
  and from `b` where it does not; `math.any(c)` and `math.all(c)`; and `bits.mask(c)`, a whole
  number with bit `i` set where element `i` holds, to count with `bits.popcnt` or walk with
  `bits.ctz`. Conditions are joined as those whole numbers are (`&`, `|`): a `bool` has no `&`
  in Strata, so an array of them has none.
- **A `[N]bool` in memory is its bytes,** as now. Between a comparison and what uses it the
  compiler keeps it in a register as the instruction made it, and writes the bytes only where
  the program stores it.
- Arrays of different lengths or different number types do not mix, and nothing converts by
  itself, as between two numbers.
- A slice (`[]T`) has no operators: its length is not known when compiling and a result would
  need somewhere to go. Slices have functions (below).

It is not operator overloading. A program cannot say what `+` means; no function is called and
nothing is allocated. As Odin has it for its arrays, and C3, Zig and the shading languages for
their vector types.

**Names for the elements.**

- On a fixed array of two, three or four numbers, a name made only of the letters `x`, `y`, `z`
  and `w` picks those elements in that order. One letter gives the element (`v.x` is `v[0]`);
  several give a new array (`v.zyx` is `[v[2], v[1], v[0]]`, `v.xy` the first two, `v.xxx` the
  first three times over).
- `r`, `g`, `b` and `a` name the same four, for colours. The two sets are not mixed in one name
  (`v.xg` is refused).
- A letter past the array's end is refused when compiling, as a constant index out of range is.
- It can be assigned to when no letter is written twice: `v.x = 1.0`, `v.xy = [1.0, 2.0]`,
  `v.yx = v.xy` (which swaps); not `v.xx = ...`.
- A name followed by `(` is a call, as now: `v.xy` picks elements and `v.xy()` calls `xy`.
- An array of any length is still read and written by number, `v[i]`.

This is the rule of the shading languages and C3, word for word.

**The functions that combine a vector's elements**, in `std.math`: `dot`, for any length and
number type; `cross`, for three elements; `norm` (how long it is), `normalize` and `distance`,
for floats. `norm` and not `length`: arrays and slices already have
`.len`, how many items they hold, and two words that near each other for two things would be
mixed up.

**A vector with a name of its own** is a distinct array: `type Vec3 = distinct [3]f32`, with its
methods (`fn Vec3.dot`). It has its base's arithmetic, element names, indexing and literals, as
a distinct number has its base's.

**What is not a vector stays a record.** A quaternion is four numbers whose product is not
element by element; as an array, `q1 * q2` would build and be wrong. A type whose `*` means
something else is a record with methods.

### Whole arrays

- **Functions over slices have a module of their own, with `std.math`'s names:**
  `vmath.sin(out, xs)`, `vmath.sum(xs)`, `vmath.dot(xs, ys)`. A function that gives an item for
  each item takes where to put them first. It is where others keep them: C#'s
  `TensorPrimitives.Sin(x, destination)`, Swift's `vForce.sin(x, result:)`, NumPy's
  `np.sin(x, out=y)`, Intel's vector math, each beside the math for one number and under the same
  names. `std.simd` held them; in Rust, Zig, Go and C++ that word names types of a fixed number
  of lanes, which Strata's arrays are, so the module is named for what it holds: `std.vmath`,
  after the name Intel's and Apple's libraries give this, vector math.
- **A function over a slice** (`out[i] = sin(x[i])`) gives, for each item, the bits the single
  call gives. It is the same algorithm run on several items at a time.
- **A named sum has one meaning, for a fixed array and for a slice:** eight running totals, the
  items dealt to them in turn, joined in pairs at the end ((1 + 2) + (3 + 4)) + ((5 + 6) + (7 +
  8)); a total that was dealt no item takes no part, so one item's sum is that item and three
  items' is ((1 + 2) + 3). The same on every target. NumPy's sums are built so.
- **`dot` adds each product to its total with the fused multiply-add,** which is part of what it
  is. For eight items or fewer each total holds one product, rounded as `*` rounds it.
- A named sum is not the bits a loop adding one item at a time gives, and says so. For four items
  it is (1 + 2) + (3 + 4), not ((1 + 2) + 3) + 4.

### Intrinsics: what the compiler does for `std`

Strata owns its whole compiler, so `std` may hand work to it wherever the processor has an
operation the language cannot otherwise say well. One rule gates every such function, the one
`std/bits.str` already keeps ("the bodies below are what each one means, and a test holds the
compiler to them"):

1. **It is a function of `std` with a body written in Strata.** The body is what it means, and
   is its portable form.
2. **The compiler may put instructions in place of the body only where they give the same
   result for every input.**
3. **A test holds the compiler to the body,** on every target.
4. **It has one name,** the one a reader of another language expects. No built-in of the
   compiler's own stands beside a function of `std` that wraps it.
5. **It earns its place by measurement,** and costs a program neither size nor time to build.

Compile-time evaluation and rails' exact engine need nothing new for one: they run the body.
That holds because of where the body is replaced: in the optimizer, after the program is lowered,
and after a call with constant arguments has been worked out by running the body. The
compile-time interpreter and rails' exact engine take the program as lowered and never see the
replacement. Today it is the other way: `sqrt`, `popcnt`, `ctz` and `clz` are operations made at
lowering, and each is written out four times over (the emitter, `src/comptime/interp.rs`, the
optimizer's folding of constants in `src/opt.rs`, and `rails/src/exact/machine.rs`), with
nothing but care to keep the four alike. A new target starts with every one working through its
body and takes instructions one at a time, each held by the same test.

**Floats**, each of which IEEE 754 fixes exactly:

- the square root (there today);
- the magnitude, the sign taken from another value, the negative;
- rounding down, up, toward zero, to the nearest with ties away, to the nearest with ties to even;
- the bits of a float as a whole number, and back;
- the lesser and the greater of two, by the NaN rule above;
- one of two values chosen by a condition, with no branch, as `math.select(c, a, b)`. It is a
  function: both values are worked out, whichever is chosen, where an `if` works out one;
- the fused multiply-add, as `math.fma`, wherever a program or `std.math` itself calls it by
  name.

Everything else in `std.math` is written in Strata on these.

**Whole numbers.** Math is whole numbers too, and the processor has operations for them the
language cannot say in one step:

- the counts of bits and the rotations (there today, `math.popcnt`, `math.ctz`, `math.clz`,
  `bits.rotl`, `bits.rotr`);
- the full 128-bit product of two 64-bit numbers (`math.mul_wide`, written today as several
  multiplications);
- a 128-bit number divided by a 64-bit one, quotient and remainder, which `std.u128`'s division
  is built on;
- adding and taking away with a carry, for numbers wider than a register;
- `checked_add`, `checked_sub` and `checked_mul` by the processor's overflow flag, and the
  saturating forms with them;
- the bytes of a number turned round (`std.bin`).

Each under the rule: its body in Strata is there already, and stays as its meaning.

**Arrays.** Arithmetic and `std.math`'s functions on fixed arrays (above) say in the language
what the sixteen `simd_...` built-ins said one instruction at a time. Those go.

**Tidied.** `sqrt_f64`, `sqrt_f32`, `popcnt_u64`, `ctz_u64` and `clz_u64` are built-ins of the
compiler's with `math.sqrt`, `math.popcnt`, `math.ctz` and `math.clz` wrapped round them: two
names for one thing. The function of `std` is the one name.

**Kept out.** An instruction whose result differs between processors (the approximate
reciprocals), and an intrinsic put where the fault is the optimizer's: a helper that is not
written in line is mended by inlining.

### Matrices

- A matrix is held by its columns, and a vector goes on its right: `M · v` is the columns of `M`
  weighted by the elements of `v`. It is the convention of mathematics, the shading languages of
  OpenGL and Vulkan, WebGPU, glTF and most libraries, and it is the fast one: the vector
  multiplies along the way the matrix is held, so each step works on a whole column.
- Microsoft's (held by rows, the vector on the left) is the same numbers turned round:
  `math.transpose`, or one word in a shader. Nothing is added for it unless a measurement asks;
  if something is, it lives with the platform's own module, not in `std.math`.
- A matrix is an array of its columns, so `m[c]` is a column and `m[c][r]` an element, the other
  way round from how it is written on paper. `math.from_rows` makes one from rows written as
  they read.
- Its functions, in `std.math`: `mul` (a matrix by a matrix, or by a vector), `transpose`,
  `identity`, for any size; `inverse` and `determinant` for sizes 2, 3 and 4, each written out.
  A larger system is solved by a method with questions of accuracy of its own, and belongs to a
  kit.
- **The inverse of a matrix that has none is what the arithmetic gives:** infinities and NaNs,
  the same on every machine. Nothing is tested on the way; `determinant` is there to ask first.
  GLSL says the same in its own words ("undefined if m is singular or poorly-conditioned"), and
  glam's `inverse` gives a matrix that is not valid. glam and nalgebra also have a second
  function that gives an optional value (`try_inverse`), which costs each call a test and an
  unwrapping; Strata has `determinant` for the program that must know.

### Where the contract comes from

What other languages do, read for Wave 59 on 2026-12-17:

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

What they learned:

1. **Determinism comes from doing the same operations in the same order,** not from accuracy. A
   library that is 1 ulp off is reproducible if every machine runs it the same way; a correctly
   rounded one is needed only to agree with *other* libraries.
2. **What breaks it is the compiler and the platform's library,** not floating point.
3. **Tables beat series** for `exp`, `log` and `pow`, in accuracy and in speed.

### How it is proved

Kept in the repository and run with the tests:

- a digest of every function's results on a fixed sequence of arguments, worked out when
  compiling and when running, in both builds (there today);
- how far each function is from the exact result, and which properties it holds, measured
  against exact arithmetic (`tools/math_ulp.py`, there today for accuracy);
- how long each function takes beside the C runtime's (`tools/math_ulp.py --time`);
- a file of arguments and the bits each function must give, for a new target to be checked
  against before it is called one.

---

## Part 2: Making it fast

### What was measured

On an Intel Core i5-9600K, Strata 1.8.0 (`PERFORMANCE.md`, entries 49 and 57 to 59):

- **The accurate functions take 3 to 13 times the C runtime's time** (`ucrtbase.dll`): `sin` 27.8
  ns against 8.5, `exp` 14.1 against 3.8, `ln` 32.2 against 4.1, `atan` 82.0 against 6.3,
  `pow_f64` 78.2 against 24.5. The `f32` forms cost what the `f64` ones do (`pow_f32` 78.1 against
  7.9). The `fast_` forms are slower than the C runtime's accurate ones (`fast_sin` 16.5 against
  8.5). `sqrt`, written in line as one instruction, takes 0.4 ns against 3.1.
- **The C runtime is within 0.51 to 0.90 ulp,** so most of the difference is not the price of
  accuracy.
- **The larger part is the code the compiler makes.** `fast_sin` is 241 instructions, 39 of them
  arithmetic. Rewriting its source (terms paired, no branch on the quadrant) takes it from 16.4 ns
  to 13.6.
- **Ordinary code:** equal to `rustc -O3` on loops of floats over memory; 1.7 to 2.4 times slower
  where calls and branches dominate.

### Code generation for floating point

None of these changes a result. `std.math`'s digests are the test: every one must stay as it is.

| Today | To be |
| --- | --- |
| A constant is put in `rax` and moved across (`mov` and `movq`): 52 instructions in `fast_sin` | The instruction reads it from the program's read-only data |
| A comparison a branch follows is ten instructions (`ucomisd`, two `setcc`, two `movzx`, `or`, `test`, a jump) | `ucomisd` and a jump on the flags |
| Two registers hold values a call need not keep (`xmm4`, `xmm5`); the other six (`xmm6` to `xmm11`) are saved on entry and restored at every exit; `xmm12` to `xmm15` are not used | `xmm0` to `xmm5` hold values wherever no call is in the way, each instruction saying which it works in as those of whole numbers do (`working_registers`), so that most functions of floats save nothing and have no frame; the rest are used before memory is |
| The magnitude and the bit casts go through the stack; `f64_from_bits` stays a call where it is not inlined | One instruction each, as building blocks |
| A value chosen by a condition is two branches | One instruction, no branch: where `std` asks for it by name, and for a simple `if` (below) |
| `floor` and `ceil` convert to a whole number, compare and branch | The rounding instruction |
| `min_f64` and `max_f64` compare and branch | `minsd` and `maxsd` with what the NaN rule adds |

**One family of float instructions.** The set has the newer forms of every float instruction (VEX:
a destination apart from both operands, an operand read from memory at any alignment), and the
fused multiply-add and the eight-wide instructions exist in no other form. All float code is
written in them, so each instruction below is written once, a constant in memory needs no
alignment, and wide code beside narrow costs nothing. Intel's rule is kept at the edge:
`vzeroupper` before a call to, or a return to, code that may use the older forms, wherever a
256-bit register was used. Windows' rules agree: the upper halves are not kept across a call. It
is not for speed: measured, the newer forms alone gain nothing (22.0 ns against 23.0, 8.9 against
8.9; PERFORMANCE.md, entry 58), a processor of this age making a copy between registers almost
free.

The assembler has the older forms of `addsd`, `subsd`, `mulsd`, `divsd`, `sqrtsd`, `ucomisd`, the
conversions and their single forms, and `movq` both ways. It needs the newer family: those, the
forms that read from memory, the bitwise ones for the magnitude and the sign, the lesser and the
greater, the rounding instruction, a choice without a branch, the fused multiply-add, and the
counts of bits that are defined at zero (`lzcnt`, `tzcnt`). The disassembler needs each of them
too.

**A register saved only on the paths that use it: Windows allows it, and it is not taken first.**
Microsoft's unwind data provides for it by name ("shrink-wrapping"): a part of a function is
given unwind information of its own, chained to the function's, whose codes are saves made by a
`mov` into space the entry already allotted. A push, or more stack, outside the entry is not
supported, and every exit keeps one fixed shape (`add rsp` or `lea rsp`, pops, `ret`). So the
saves can be put off; the allotting of the stack cannot. Saving is made rare first (the registers
a call need not keep used first, then the inliner), and what is left is measured in step 9. An
earlier draft said Windows did not allow it, from a search that showed only LLVM declining it on
Arm; Microsoft's page says otherwise. Whether LLVM does it on x64 Windows was not found.

### Code generation that math shares with everything

- **Loops with their test at the bottom:** one jump a turn where there are two.
- **A value chosen with no branch, for a simple `if`.** The largest single thing measured
  (PERFORMANCE.md, entry 49): counting a byte that comes at random half the time, 1,061 ms with
  the branch and 155 without; Collatz 538 and 266; a search of 1,024 sorted items 137 and 29.
  Where the processor learns the branch nothing is lost (158 and 150), with one exception found:
  a fifth slower where the choice is put on the total every turn of a loop waits for, and the
  same as the branch where it is put on what is added. The rule is Go's (`branchelim.go`): each
  arm at most two instructions that cannot stop the program or touch memory; never where the
  value chosen is the address of a load; and the choice placed off the path a loop waits for.
- **A function's first test made at the call.** A function that begins by testing its argument
  and returning at once has the test written at each call, and is called only for the rest:
  `fib(38)` 162 ms with entry and exit as tidy as Windows allows, 97 so. Half its calls are for
  the small case, and each paid a whole entry and exit to return a number. GCC does it by
  default. It is part of the inliner's walk and counted in its budget.
- **The emitter's own two registers of whole numbers** (`rax`, `r11`) offered to values, as
  `xmm0` to `xmm3` are: `count_byte` has a frame today only because six values want five
  registers.
- **A test of a bit in one instruction** (`test`), and a load or an address folded into the
  instruction that uses it: small (nothing to a tenth), done while that code is open.
- **`==` on a record written out as its fields' comparisons** where the record is small: it is a
  call that walks a plan at run time today, 17 ns where the fields by hand take 3 (PERFORMANCE.md,
  entry 38). It depends on nothing here and can be done at any time.
- **Bytes loaded or stored one after another joined into one,** and a loop that copies or clears
  an item a turn made a block copy or clear (PERFORMANCE.md, entry 23): found and mended by hand
  four times so far.
- **No register kept for the frame** is worth a tenth on code that is mostly calls (`fib`, 182
  to 162) and nothing in loops. The registers and the inliner take most frames away first, so it
  is measured again after them and decided then.
- **Not planned: a loop over whole numbers worked several at a time.** `std.vmath` offers it by
  name.
- **Entry and exit:** a function that calls nothing, saves nothing and keeps nothing on the stack
  has no frame today (`frameless`, `src/codegen/emit.rs`). More functions are made to qualify,
  by the registers above; saving path by path is looked at after them (step 9).
- **Inlining more than one level deep,** and of a function of several blocks that makes a call,
  within a budget of size. The inliner takes its candidates as they stood before it began, so a
  helper's own helpers stay calls, and `std/math.str` writes its two-double sums and products out
  by hand, on some 69 lines, because of it. It becomes one walk of the program, callees first,
  each function finished before its callers look at it, as Go's and LLVM's are; a function's
  growth is capped as well as each call's cost, LLVM's lacking that being its known fault. The
  same walk works out which functions are pure.
- **Repeated work across blocks done once.** Today the optimizer finds a repeated calculation only
  within one block; the same pass is carried along the tree of dominators, which `src/opt.rs`
  already builds. A load is among them: a bubble sort loads both items again, and works out both
  addresses again, on the path that swaps them. It already moves a calculation that does not
  change out of a loop (`licm_fn`, `src/opt.rs`), but not a call, since it does not know which
  functions are pure.
- **Strata's own calling rules inside a program.** Windows' rules bind only at the edge, so more
  registers for floats in small functions are open to it. A pair of doubles needs no rule of its
  own: returned through memory it takes 2.5 ns a call against 1.3 ns written in line, the same
  as a second result through a pointer, and that time is the call and two registers saved for
  nothing, which the items above mend.

### What fixed results allow

Because a function of `std.math` gives the same bits when compiling and when running, on any
target, the compiler may:

- work out a call with constant arguments when compiling, wherever it appears;
- take two calls with the same argument for one;
- move a call out of a loop when its argument does not change;
- work out `sin` and `cos` of one angle together.

It needs to be told which functions are pure. A C compiler must be careful with each of these,
its library differing between the machine that builds and the one that runs.

### The library

- **One double.** Wave 59 carried two doubles all the way to reach 0.50 ulp, which is most of
  what the library itself costs. Two models, each read in its source:
  - `exp`, `ln`, `pow` and their kin from tables, as Arm's routines are: 128 entries and a
    polynomial of degree 5 or 6; `exp` under 0.5 + 1.11/128, about 0.51 ulp, `log` 0.52 to 0.53,
    each a little more without the fused multiply-add (`exp.c`, `log.c`, `math_config.h`).
  - `sin`, `cos`, `tan` and the inverse functions as FreeBSD's library has them (Sun's, which
    musl and Go carry too): a polynomial of degree 13 on a quarter turn either side of zero, the
    angle brought there as a double and its tail, "nearly rounded" (`k_sin.c`, `s_sin.c`,
    `e_rem_pio2.c`). Arm's routines have no `sin` for one `f64`; an earlier draft named them for
    every function.
  - Two doubles stay only where one cannot reach 1 ulp (the logarithm inside `pow`, the
    reduction of a large angle).
- **Polynomials with their terms paired,** so that the halves are worked out side by side: one
  polynomial of degree 11 takes 8.8 ns written so, and 33.7 nested.
- **The fused multiply-add, called by name,** in the polynomials and for an exact product.
  Measured with `rustc`, a result fed to the next (PERFORMANCE.md, entry 58): the paired
  polynomial 8.9 ns without it and 6.1 with; an exact product of two doubles, seventeen
  operations today (`two_prod`), 11.5 ns, and 5.5 as a product and one `fma`. Arm's routines
  give 0.52 ulp with it and 0.54 without.
- **No branch on the argument's value** in the part that does the work: the quadrant, the sign and
  the special cases chosen by arithmetic or by the choosing instruction.
- **`f32` functions with kernels of their own,** worked out in `f64` (Arm's `sinf` does so and is
  within 0.56 ulp, its `expf` 0.502), shorter than the `f64`
  ones since an `f32` needs fewer terms.
- **Each function measured before and after,** for accuracy and time, the digests changed once.

The mark to pass first is the C runtime's time for the same call; after it, as fast as it can be
made. A function written in line where the C runtime's is a call should beat it, as `sqrt` does.

### Arithmetic on arrays

One step of 4,096 particles, `p = p + v * dt`, a particle a step (PERFORMANCE.md, entry 60):

| Written | Time |
| --- | --- |
| A field at a time, by hand | 1.40 ns |
| Records with methods, `p.add(v.scale(dt))` | 1.72 ns |
| What the compiler would write, the whole expression an element at a time | 1.40 ns |
| What it would write with an array made for each operator | 1.78 ns (`[3]f32`), 2.36 ns (`[4]f32`) |
| `[3]f32` through functions generic over type and length, the only way today | 13.9 ns |

- **The compiler takes a whole expression and works it out one element at a time,** with no
  array in between: `p + v * dt` is `p[i] + v[i] * dt` for each `i`. Parts that are not
  element-wise (a call, a single number) are worked out once, first, left to right. It is the
  hand-written figure with the optimizer as it stands.
- **A short array is opened out; a long one is a loop.** `[1024]f32 + [1024]f32` is a loop over
  its items.
- **A small array of numbers is worked in one register,** an operation an instruction, whatever
  its length, and a name of several letters is a shuffle. The bits are the same: each lane is the
  operation on one element.
- **No array is padded or lined up for it.** A `[3]f32` stays 12 bytes, as graphics buffers want
  it, and every array keeps the layout arrays have. The set's instructions read memory at any
  alignment, which is what made older libraries keep a 16-byte vector of three beside the
  12-byte one.
- **An array is loaded and stored by its own bytes.** A store writes the array and nothing
  beside it (12 bytes as 8 and 4): the compiler makes no write the program did not, since another
  thread may hold what lies next to it. A load may take 16 bytes at once where the record or
  array around it is known to have them; else it too is 8 and 4. A lane with no element in it
  holds whatever came, and no flag or trap can tell.
- **What fills a register** with the set: 128 bits is `[4]f32`, `[2]f64`, `[4]i32`, `[2]i64`,
  `[16]u8`; 256 bits is `[8]f32`, `[4]f64`, `[8]i32`, `[4]i64`, `[32]u8`. A longer array is
  several registers, then a loop.
- **Measured** (PERFORMANCE.md, entry 60; ns a particle a step, for 4,096 particles and for
  4,000,000, which do not fit the caches):

  | Layout | 4,096 | 4,000,000 |
  | --- | --- | --- |
  | Two `[3]f32`, an element at a time | 1.15 | 2.06 |
  | Two `[3]f32`, each worked in a register | 0.63 | 1.94 |
  | Two `[4]f32`, an element at a time | 1.50 | 2.74 |
  | Two `[4]f32`, an instruction an operation | 0.50 | 2.40 |
  | Eight particles to a block, each coordinate an `[8]f32` | 0.24 | 1.53 |
  | A slice for each coordinate, eight at a time (`std.vmath`) | 0.29 | 1.43 |

  A `[3]f32` at 12 bytes takes nearly all that 16 bytes would give, and is the faster of the two
  once memory is what is waited for, being a quarter smaller. Who wants 16 bytes writes
  `[4]f32`.
- **A comparison that gives a bit for each lane is what throughput code ends in:** which of
  eight spheres are in front of a plane, which of eight boxes a ray meets. Culling spheres against
  a frustum (PERFORMANCE.md, entry 60; ns a sphere, for 8,192 and for 4,000,000): one sphere, a
  plane at a time, 5.95 and 10.3; eight at a time with arithmetic and `min` alone, each of the
  eight then tested by itself, 1.11 and 1.29; eight at a time with `math.ge` and `bits.mask`,
  0.74 and 1.09; and one sphere as it is with the six planes filling the register, 1.07 and
  1.30, which cannot be written without the comparison.
- **All eight lanes are reached where eight values of one kind lie together,** and the program
  says so by how it keeps them: eight particles to a block with each coordinate an `[8]f32`
  (which takes no more memory than `[3]f32`s do), or a slice for each coordinate. The compiler
  does not regroup a loop over `[3]f32`s into eights. An earlier draft left a `[3]f32` an element
  at a time, from a measurement made without the set's instructions.
- **It costs a program nothing it does not use:** a few instructions at each use, no functions
  copied for each type and length, no tables. A library offering the same through functions
  cannot: one for Rust keeps its element names behind a switch because they add about 0.6 MB.

### Slices

- A function over a slice, several items at a time, by the same algorithm: several times a
  single call's speed for audio and graphics, which call these over whole buffers.
- How many items at a time is the target's to say; the bits are the same whatever it is.

### Size and the time to build

- A program gets the tables of the functions it calls and no others. Four functions (`sin`, `ln`,
  `pow_f64`, `atan2`) add 20 KB and 50 ms to a build today, whatever the program's size.
- Tables stay worked out when compiling, where they can be checked, unless the 50 ms grows.
- Inlining is given a budget and its effect on size measured with its effect on speed: the size
  of a fixed set of programs is recorded beside their times.
- A million lines build in 38.5 s on one thread with 3 GB of memory today (entry 57). This design
  must not move that the wrong way.

---

## Part 3: What must change

### The compiler

| Where | What |
| --- | --- |
| `src/builtins.rs` | Each intrinsic known by its function in `std`; the built-ins of the compiler's own that `std` wraps (`sqrt_f64`, `popcnt_u64` and their kin) and the sixteen `simd_...` ones taken out |
| `src/ir.rs`, `src/typed_ast.rs` | An operation for each building block; a call known to be pure |
| `src/opt.rs` | The inliner's walk, depth and budget, and a function's first test made at the call; pure calls worked out, joined and moved; work moved out of loops; repeated work and loads across blocks; a simple `if` made a choice; bytes joined and copying loops made block copies; nothing that regroups a float |
| `src/codegen/regalloc.rs`, `src/codegen/emit.rs` | The registers floats may use; constants from memory; comparisons on the flags; loops turned round |
| `src/codegen/x86_64.rs` (1,547 lines, 142 instructions, each written out), `src/codegen/disasm.rs` (799 lines) | The newer family in a general form, each new instruction written and read back. Three instructions of it are there by hand today (the 256-bit moves and `vzeroupper`), and the disassembler reads those and no others |
| `src/codegen/emit.rs`, the entry stub | The check of the processor, before `main` and in `DllMain`, written beside the report of a full stack (`OverflowReport`) |
| `src/linker/pe.rs`, `src/linker/coff.rs` | Float constants in read-only data, each once |
| `src/codegen/x86_64.rs`, `src/codegen/emit.rs` | An operand in memory is a base, a displacement and an index today (`Mem`); a constant in read-only data is found from the instruction's own address, a form only three whole-number instructions have. `Mem` gains it, and `RelocKind` a kind for a constant |
| `src/linker/pdb.rs` | A `--debug` build tells the debugger each local's place as an offset from `rbp` (`S_REGREL32`). If step 9 gives the register up, the place is told from `rsp`, or a `--debug` build keeps the register |
| `src/comptime/arith.rs`, `interp.rs`, `eval.rs` | Nothing for each intrinsic: its body is run. The interpreter's own `sqrt`, `popcnt`, `ctz` and `clz` go with the operations made at lowering, unless a body is too slow to run while compiling, where the operation is kept and said so |
| `src/sema.rs` | The order an expression is worked out in, if it is to be checked; messages that name the right function for a common wrong one; the operators on fixed arrays of numbers and a number beside one, refused on arrays of arrays with a message naming `math.mul`; `std.math`'s functions taking a fixed array an element at a time; names of letters on short arrays, read and assigned; a float literal taking the other operand's type on either side (BUGS.md 375); a named constant with no type written taking its type where it is used; `==` on a small record written out as its fields' comparisons; a fixed array of numbers cast to another number type; a distinct array indexed, written as a literal and given its base's operators (BUGS.md 376) |
| `src/sema.rs`, `src/typed_ast.rs` | Arithmetic on arrays, the casts of arrays and `std.math`'s functions on arrays are the kinds of expression there are already (an operator, a cast, a call), with an array for their type; a name of several letters is an array literal of indexes. No kind is added. Seven places walk every kind of the checked program's expressions (`src/ir.rs`, `src/escape.rs`, `src/comptime/eval.rs`, `src/comptime/interp.rs`, `src/lsp.rs`, `rails/src/exact/rewrite.rs`, `rails/src/stat/mod.rs`), and a new kind is work in each; `src/comptime/eval.rs`, which works expressions out, learns the operators on arrays |
| `src/ir.rs` | An operation on arrays lowered as its elements' operations, of the kinds the IR has, with no array in between, and a note beside them of which belong to one operation on an array. Rails' engines and the compile-time interpreter run the elements' operations and do not read the note |
| `src/opt.rs`, `src/codegen/` | A noted group still whole after the optimizer's other work is made one operation in a register (decision 63). Nothing before the optimizer sees a wide operation |
| `src/fmt.rs`, `src/lsp.rs`, `src/docgen.rs` | Names of letters shown and completed as an array's elements |

### `std`

| Where | What |
| --- | --- |
| `std/math.str` (3,392 lines, 73 tests) | One name for one operation; every accurate function in one double; `f32` kernels; the NaN rule in `min`, `max` and `clamp`; the building blocks in place of the hand-written ones; the digests changed once |
| `std/simd.str` | Becomes `std/vmath.str`, the module of functions over slices, under `std.math`'s names, with the named sums. Its vector types go with the built-ins; its question to the processor (`wide`) goes |
| `std/math.str`, `std/u128.str`, `std/bin.str` | The whole-number intrinsics: the bodies there today kept as their meaning, the compiler's instruction held to each by a test |
| `std/math.str` | `dot` for arrays of any length and number type, `cross` for three elements, `norm`, `normalize` and `distance` for floats; `abs`, `min`, `max`, `clamp`, `sign` and `compare` for any number type; `ipow`; `max_of`, `min_of`, `epsilon` and `min_positive` by type; `mul`, `transpose` and `identity` for matrices of any size, `inverse` and `determinant` for 2, 3 and 4; `from_rows` |
| `std/math.str`, `std/bits.str` | What "What `std` gains" lists; the counts of bits moved to `std.bits` and made to take any whole-number type; `gcd` for any |
| `std/reflect.str`, `std/bin.str` | The one NaN where a float's bits are hashed or written. Comparing stays by value, as it is |
| `std/num.str`, `std/fmt.str`, `std/io.str` | Checked against the NaN rule; nothing else expected |
| `std/rand.str`, `std/time.str`, `std/sys.str`, `std/cpu.str` and the rest | The comment rule: what is not deterministic or not portable says so |

### Rails

Read whole on 2026-12-19. Rails takes the program in two forms, and which form decides what a
change here costs it:

- **As lowered, before the optimizer.** The exact engine lowers the checked program itself and
  runs that (`rails/src/exact/mod.rs`); the compiled engine's checks and `mutate`'s changes are a
  pass of the tool's own, run "on the program as lowered: before the optimizer and code
  generation" (`src/driver.rs`). So what this design changes in the optimizer and the emitter
  (registers, choices with no branch, inlining, instructions in place of bodies) reaches none of
  them, and what it changes at lowering reaches all three.
- **As built.** `native` runs the real program, with rails' own `mem` and `sync` in place of
  `std`'s, and reads the stack the program writes when it stops, which `std.trace` gets from
  Windows by the unwind data.

| Where | What |
| --- | --- |
| `rails/src/exact/machine.rs` | It answers `cpuid` with nothing and `xcr0` with 0 ("no processor features: code that asks takes its plain path"). `std.cpu`'s check of the processor would then refuse to run under rails: the engine answers as a processor that has the set |
| `rails/src/exact/machine.rs` | Its own `sqrt`, `popcnt`, `ctz` and `clz` go with the operations made at lowering, and the sixteen `simd_...` operations (`simd`) with the built-ins. Where a body is too slow to run an instruction at a time (`math.fma`, which every default function may now call, and `sqrt`), the operation is kept there and in the compile-time interpreter, said so, and held by the same test |
| `rails/src/exact/rewrite.rs` | It walks every kind of expression with no catch-all, so rails does not build until a new kind is walked. None is made (the row for `src/sema.rs` above). Its own rule stands: "if the language gains a way to read memory, rails has to learn it here"; a letter on an array reads numbers only, which need no check |
| `rails/src/compiled/`, `rails/src/mutate/` | Nothing: both work on the program as lowered |
| `rails/src/native/` | Nothing in rails. The program it runs gets the new entry and exit; its stacks come by the unwind data, so they do not need the frame's register |
| `rails/std/*.str` | Nothing: rails' own `mem`, `sync`, `fs`, `mmap`, `pipe`, `proc` and `testrun` call no function of `std.math` |
| `rails/src/stat/mod.rs` | It walks the checked program's expressions; nothing while no new kind is made |

### Tools and tests

| Where | What |
| --- | --- |
| `tools/math_ulp.py` | The new names; time against `ucrtbase.dll`; the properties each function promises |
| `std/math.str`'s digests | Unchanged through the code generation; changed once with the library |
| `tests/integration.rs`, `test_m353_the_same_bits_everywhere` | It refuses every fused multiply-add instruction and pins which NaN an operation gives: both change. A fused instruction is allowed where the source calls `math.fma` and nowhere else, so an operator fused by mistake still fails |
| A new suite | The kernels and whole programs timed beside the C runtime's and `rustc`'s, kept from the measurements of entries 49, 57, 58 and 59 |
| A new file | Arguments and the bits each function must give, for a new target |

### Documents

- `docs/math.md`, written last (M395): what Strata's math is as built, naming the version it
  was implemented in. The names, the conversions, the NaN rule, the order of evaluation, each
  function's accuracy, and the processors a program runs on, by year.
- `REFERENCE.md`: a link to it, in place of its own lines on math.
- `SPEC.md`, "Floating point": the contract of Part 1, as each milestone makes it true.
- `STD_MATH_NET_FILES.md` is taken away: its math is in this document, the rest in
  `STD_NET_FILES.md`. `std/math.str`'s comment on its pinned digests names this document.
- `PERFORMANCE.md`: entries 26, 27, 58 and 59 closed as each part lands.

### Kits and programs, after

Surveyed and mended once the design is built. Counted on 2026-12-19:

| | Calls of a name that goes | Of them `min`, `max`, `clamp` | Files |
| --- | --- | --- | --- |
| `kit` | 589 | 401 | 65 |
| `tests` | 139 | 9 | 41 |
| `examples` | 52 | 41 | 8 |
| Strata3D2 | 242 | 105 | 53 |

- **The names** are refused by the compiler at each call: a script renames them.
- **`min`, `max` and `clamp`** change with no error where a NaN reaches them: each use that cleans
  a value up by clamping it is looked at.
- **Results pinned to the last bit** (tests that hash audio, examples that print floats) are
  regenerated in a step of their own, so that a real fault is not lost among expected changes.
- Kits' private copies of `atan2`, `acos` and `lerp` are replaced.
- **Vectors written as records** become arrays where their arithmetic is element by element: 16
  such types in `kit` (`Vec2`, `Vec3`, `Vec4`, `Point`, `Color3`, `Rgba` and others, of `f32`,
  `f64`, `i32`, `i64` and `u8`), 5 in `examples`, 4 in Strata3D2. `kit.math.linalg`'s `Vec2`,
  `Vec3` and `Vec4` become distinct arrays and its `Mat4` an array of them; `Quat` stays a
  record.

---

## Decisions

Taken with the user on 2026-12-18 and 19.

1. **The same bits everywhere, true to itself in each version.** Results may change between
   versions of Strata, for accuracy or speed, named in the Progress Log; never between machines.
2. **Speed is asked for by name, in `std`.** No block or flag changes what arithmetic means.
3. **No function chooses its code by the processor it runs on.** Kept as it was, for the day
   Strata builds for another target: what the building machine works out is what the target
   works out.
4. **What is not deterministic or not portable says so in its comment, and the portable form
   exists.**
5. **The default is within 1 ulp,** one algorithm for each function; `cr_` and `fast_` are
   variations. It is the common contract, and it leaves nearly all the speed open.
6. **Defaults are the common case; variations are opt-in.**
7. **A NaN is one value,** fixed where a float's bits become data (the bit casts, hashing,
   comparing, writing out), not after every operation.
8. **Breaking is allowed.** One name for one operation, and a NaN through `min`, `max` and
   `clamp`; kits and programs mended after.
9. **Run time first, then size, then the time to build,** and easy to reason about throughout.

10. **Left to right** is the rule for the order an expression is worked out in.
11. **"Never vectorises" says what it protects:** the optimizer never changes which values an
    operation combines, or in what order. Several items of a slice at a time is allowed; a sum
    regrouped is not.
12. **One build, one set of instructions: x86-64-v3 on x86-64.** Chosen for speed, the machines
    it leaves out known; no option names another set. (First written as "a normal build is the
    portable one; a build for newer processors is asked for", which supposed an option Strata
    does not have.)
13. **Every default function is in range, symmetric and exact where the result is a float.** That
    a rising function never falls is promised only where its documentation says so.
14. **A named sum is eight running totals joined in pairs.**
15. **No mode flushes very small numbers to zero,** until something measured asks for one.
16. **A vector is a fixed array of numbers.** No vector type is added; `[4]f32` is the four-`f32`
    vector.
17. **Arithmetic on fixed arrays of numbers is element by element,** a single number standing
    for an array of it on either side. It is the language's, not a program's: no operator
    overloading.
18. **An operator never combines elements in different places.** `dot`, `cross`, `norm` and a
    matrix product are functions.
19. **Letters name the elements of a short array:** `x y z w`, and `r g b a` for the same four,
    never mixed; one letter is the element and several a new array; assigned to when no letter
    repeats.
20. **A named vector is a distinct array; what is not element-wise stays a record.**
21. **Math is made whole now,** as part of making the language stable: once this is built it is
    not opened again without a reason.
22. **One rule gates every intrinsic:** a function of `std` whose body in Strata is its meaning,
    which the compiler may replace only with instructions that give the same result, held to it
    by a test, under one name, earned by measurement. Set as the bar generally.
23. **A matrix is held by its columns, with the vector on its right.**
24. **Nothing for Microsoft's convention** unless a measurement asks; then with the platform's
    module.
25. **A `[3]f32` gets no layout of its own, and a pair of doubles no calling rule of its own.**
    (It said a `[3]f32` gets no treatment of its own and is worked an element at a time, measured
    before the set of instructions; decision 63.)
26. **Kits do not steer the design.** They change to follow it, which is why they are apart
    from `std`.
27. **What affects math is in this design,** so that it is done once: the whole-number
    intrinsics with the rest.
28. **The compiler works out which functions are pure; the language has no word for it,** as it
    has none for writing a function in line or for running one while compiling. A function is
    pure when it depends only on its arguments and read-only data, writes nothing outside
    itself, cannot stop the program, and calls only such functions. What is worked out is shown
    by the tools, and a test holds `std.math`'s functions to it. A word can be added later
    without breaking a program, should a call through a function value ever need one.
29. **`norm`, not `length`,** for how long a vector is.
30. **Operators are for arrays of numbers, not arrays of arrays.**
31. **The functions are in `std.math`:** `dot`, `cross`, `norm`, `normalize`, `distance`; `mul`,
    `transpose`, `identity`, `inverse`, `determinant`.
32. **`inverse` and `determinant` for sizes 2, 3 and 4;** the product and the transpose for any.
33. **`std.math`'s functions take a fixed array an element at a time;** a program's own do not.
34. **A program on a processor without the set says so and stops,** by a check at its start; a
    DLL refuses to load. The check picks no code.
35. **REFERENCE.md names the processors by year,** and the set may rise in a later version, since
    it changes no result.
36. **The default functions may call `math.fma`.** Every target has it and it is exact. An
    operator is never fused.
37. **All float code is in the newer forms of its instructions,** one family, for the work it
    saves and not for speed.
38. **`std.simd` asks the processor nothing.** `cpu.features()` stays, for a program's own use.
39. **The order of the work is the one below,** from what the allocator, the emitter and other
    compilers showed. (It said no register is saved path by path, taking Windows not to allow
    it; decision 59.)
40. **`math.from_rows` stays.**
41. **`std` gains what a reader of other languages looks for** (the table under "What `std`
    gains"), each with the meaning it has everywhere.
42. **`sign` gives zero for zero; `compare` puts a NaN last, as one value; `min_num` and
    `max_num` pass over a NaN,** by name.
43. **Bits have one home, `std.bits`,** and their counts take any whole-number type.
44. **A float to a whole-number power by multiplying is `fast_powi`,** its error in its comment.
45. **Not added: what is one thing said twice** (`norm_squared`, a `powi` under the default's
    rule) **or has no agreed meaning** (`fract`).
46. **A named constant with no type written takes its type where it is used.** A rule of the
    language. A limit that differs by type is a function of the type.
47. **`std.math`'s functions take an array an element at a time where their arguments and result
    are all one number type.** A rule of the language, not an intrinsic.
48. **One name for whole numbers too** (`abs`, `min`, `max`, `clamp`, `sign`, `compare`); a
    whole-number power is `ipow`, and stops on a negative power.
49. **A named sum has one meaning for arrays and slices,** and `dot` is fused.
50. **`lerp` keeps its promises,** written with choices.
51. **The inverse of a matrix that has none is what the arithmetic gives.**
52. **A fixed array of numbers is cast element by element.**
53. **A `fast_` function not faster than its default goes.**
54. **Functions over slices have a module of their own, `std.vmath`, under `std.math`'s
    names,** as other languages keep them.
55. **A simple `if` is made a choice with no branch,** by Go's rule, the choice placed off the
    path a loop waits for. Decision 39's note that an `if` stays a branch is withdrawn: it was
    reasoned, and the measurement went the other way.
56. **A function's first test is made at the call; the emitter's two registers of whole numbers
    are offered to values; `==` on a small record is written out; bytes are joined and copying
    loops made block copies.** Small things (a bit's test, folded loads, a loop's test at its
    bottom) are done while their code is open.
57. **No register kept for the frame is decided after the registers and the inliner,** by
    measuring again.
58. **Every one of these is measured when it is built,** before and after, on the kept
    measurements, and stays only if it gains. What is in this document was measured on six
    kernels written by hand; a whole program may say otherwise.
59. **Saving a register on some paths only is allowed by Windows** (chained unwind information)
    **and is measured in step 9 with the frame.** Decision 39 took it not to be allowed.
60. **An intrinsic's body is replaced in the optimizer, after lowering,** so that compile-time
    evaluation and rails' exact engine run the body and need nothing of their own; the four
    operations made at lowering today move to it.
61. **Arithmetic on arrays adds no kind of expression and no kind of operation before the
    optimizer.** In the checked program it is an operator, a cast or a call with an array for its
    type; lowered, it is its elements' operations with a note of which belong together; the
    optimizer makes a noted group one operation in a register. So the seven places that walk
    every kind, and rails' engines, learn nothing new. A part that is not a plain name is worked
    out once, before the elements are. (First agreed as the checker writing each element out;
    decision 63 needs the group kept, which that would have thrown away.)
62. **Rails' exact engine answers as a processor that has the set.**
63. **A small array of numbers is worked in one register whatever its length, and never padded
    or lined up for it.** It is loaded and stored by its own bytes; a store writes nothing
    beside it. `[8]f32` and `[4]f64` fill a register as `[4]f32` does.
64. **Arrays are compared element by element by name** (`math.lt` and its kin, giving a
    `[N]bool`), **and a `[N]bool` is used by `select`, `any`, `all` and `bits.mask`.** In `std`
    and not a kit's, which decision 45's list had it: a kit cannot reach the instruction.
65. **A function of `std.math` that answers yes or no gives a `[N]bool` for an array.**
66. **The least and the greatest element of an array, and its place, are in `std`.**
67. **The reference is one document, written last:** `docs/math.md`, saying what Strata's math
    is as built and naming the version of Strata it was implemented in, with `REFERENCE.md`
    linking to it. This document is deleted by the milestone that writes it (M395), as the
    roadmap has a design retired.
68. **The math is built before networking and files** (Waves 62 to 69 before 60 and 61), and
    each wave has a kit that leans on its work, the last of them culling against a frustum, the
    user's measure of throughput.

Decisions 10 to 15 were the open questions of this document's first draft, settled by the user on
2026-12-19 as proposed; 16 to 21 were settled the same day after looking at what Odin, C3, Zig, D,
Swift, Rust, Go and the shading languages do; 22 to 26 after the open items were researched and
measured (PERFORMANCE.md, entry 60), 27 to 33 the same day. 12 was rewritten and 34 and 35 added
the same day, after which processors lack the set was looked up; 36 to 40 the same day, after the
fused multiply-add and the newer forms were measured (PERFORMANCE.md, entry 58); 41 to 45 the same
day, after `std` was compared with six other languages' libraries; 46 to 54 the same day, after
this document was read whole and each point checked against other languages or tried; 55 to 58 the
same day, after each change was made by hand to the instructions Strata writes and timed
(PERFORMANCE.md, entry 49). 59 and 60 the same day, after the document was checked against primary
sources and the code ("What was checked", below); 61 and 62 the same day, from reading rails and
the places that walk the checked program; 63 to 66 the same day, after the layouts and a frustum
cull were measured with the set's instructions (PERFORMANCE.md, entry 60); 67 and 68 the same day,
when the work was put into the roadmap. 67 and 68 were taken the same day, when the work was put
into the roadmap.

## Still to decide

Nothing. What is left is the detail each part settles as it is built: how many terms a kernel
has, which instruction stands for which body, the wording of each message.

## The order of the work

Agreed on 2026-12-19, and in ROADMAP.md as eight waves:

| Wave | Milestones | Steps |
| --- | --- | --- |
| 62 | M363 to M367 | 1 and 2, with `==` on a record |
| 63 | M368 to M371 | 3 and 4 |
| 64 | M372 to M374 | 5 and 6 |
| 65 | M375 to M378 | 7, 8 and 9 |
| 66 | M379 to M382 | 10 and 11 |
| 67 | M383 to M387 | 12, and pointers that say one or a row (SPEC.md) |
| 68 | M388 to M391 | 13 |
| 69 | M392 to M396 | 14 and 15, and the reference |

Each step is what the ones after it stand on, so that nothing is built twice. Steps 2 to 10 change
no result: `std.math`'s digests stay as they are through all of them and are the proof of each.
Every change is measured when it is built, before and after, on the measurements of step 2, and
stays only if it gains (decision 58).

1. **What is already true, stated:** the order an expression is worked out in and what a float
   made a whole number gives, in SPEC.md, each held by a test. The rest of the contract is not
   written ahead of the code: the roadmap's references say what is. A milestone that makes a
   line of REFERENCE.md or SPEC.md false mends that line, and the reference is one document
   written last (decision 67).
2. **The measurements kept in the repo,** and tests of what the compiler writes. The kernels
   beside `rustc`'s and the C runtime's, the size of a fixed set of programs, the time to build a
   million lines. And, as Go keeps (`test/codegen`), tests that a line compiles to the
   instruction meant, read from `strata disasm`: every later step lands with one, so that none
   can slip back unseen.
3. **The instructions:** the newer family in the assembler and the disassembler, every
   instruction the later steps need, written once; and the check of the processor at a
   program's start.
4. **Constants in memory,** each once, and operands read from memory.
5. **The registers,** within Windows' rules. For floats: a list of working registers for each
   instruction, as whole numbers have; arguments kept where they arrive; a constant counted as
   needing no register. For whole numbers: the emitter's own two offered to values. The
   allocator's own check is given the same rules, and the allocator is run against its check on
   made-up programs, as Cranelift's is.
6. **Comparisons and choices.** A comparison of floats on the flags: for `<` and `<=` the
   operands are turned round, so that a NaN needs no check of its own; `==` and `!=` keep one. A
   value chosen with no branch, for `std` by name and for a simple `if` by the rule. A bit
   tested in one instruction; loads and addresses folded into the instruction that uses them.
7. **One walk of the program, callees first:** the inliner with its budget, a function's first
   test made at the call, and purity. It ends every function being optimized twice
   (PERFORMANCE.md, entry 4).
8. **Repeated work and repeated loads across blocks done once;** pure calls joined, worked out
   when compiling, and moved out of loops. Then bytes joined and copying loops made block copies.
9. **The frame, measured again:** whether a register is still worth keeping for it, and whether
   saves put off to the paths that need them gain. Stack traces are no reason to keep it:
   `std.trace` asks Windows (`RtlCaptureStackBackTrace`), which reads the unwind data.
10. **The intrinsics,** each a function of `std` with its body, its instruction, and a test that
    the two agree; the built-ins they replace taken out. After the inliner, since a body must be
    written in line to cost nothing.
11. **Strata's own calling rules,** measured before anything is changed. The steps before may
    leave little to gain: decision 25 found a pair of doubles returned through memory to cost
    what the call and two saved registers cost, not the memory. What is open to it: which
    registers of floats a call need not keep, and a small record returned in registers as it is
    already passed. The rules at the edge are kept whatever changes: a function is handed to
    foreign code as it is only where both sides keep the same registers, and every register
    Windows expects kept is saved where foreign code enters.
12. **The language's part:** BUGS.md 375 and 376 first; a named constant taking its type where it
    is used; a fixed array cast element by element; then the operators and the letters on
    arrays, worked out an element at a time; then `std.math`'s functions taking an array, and
    giving a `[N]bool` where they answer yes or no.
13. **The library, in one pass:** one double, paired terms, `math.fma`, no branches, `f32`
    kernels; one name for each operation, for whole numbers too; what `std` gains, the comparisons
    of arrays and what uses them among it; bits in `std.bits`; the NaN rule; all across `std`,
    `tests` and `examples`; the digests changed once; accuracy and time measured before and after,
    and each `fast_` function kept only if it is faster.
14. **`std.vmath`:** functions over slices and the named sums; and small arrays of numbers worked
    in one register (decision 63).
15. **Kits and programs** surveyed and mended.

Apart from the order, depending on nothing in it: `==` on a small record written out as its
fields' comparisons. And last of the code generation, being the least sure to gain: a loop's
test at its bottom and a pointer stepped where an index is multiplied (nothing to a tenth here;
Go measured one program 7% slower for the first).

## What was checked

On 2026-12-19 every claim in this document that rested on memory was looked up in the page that
owns it, read in full and not as a search's summary, and Part 3 was read against the code.

**Wrong, and mended above:**

- That Windows does not allow a register to be saved on some paths only. It does (decision 59).
- That Arm's routines are the model for every function. They have no `sin` for an `f64`; the
  trigonometric functions follow FreeBSD's.
- That a float's `mod_floor` is exact. It is the nearest float, and can be the divisor.
- That compile-time evaluation and rails need nothing for an intrinsic, with no word of where
  the body is replaced. Today's four operations are each written out four times (decision 60).
- That the assembler has no instruction of the newer family. It has three.

**Held, each read at its source:** an exit's fixed shape and a function with no frame (Microsoft);
`vzeroupper` at the edge (Intel) and the upper halves not kept across a call (Microsoft); a NaN
through `min` in Java, Go, JavaScript and WebAssembly, and passed over in Rust and Zig; one NaN
where bits become data, and the order `compare` gives (Java); `sign` of zero, `round` and `modf`
(WGSL, Java, Go, Rust); functions and operators spread over vectors, lengths for floats only, and
the letters (C3, Zig, WGSL); sums, `sign`, `sin_cos`, `lcm` and the rest in a math module (Odin,
Go); the accuracy and the tables of `exp` and `log`, and `f32` functions worked in `f64` (Arm);
an inverse that is undefined (GLSL) or not valid (glam); a function's first test made at the call
and no register kept for the frame as GCC's defaults; a Pentium of 2020 without AVX (Intel).

**Not found, and still from memory:**

- Whether LLVM saves on some paths only on x64 Windows.
- AMD's years, and the year Intel's desktop Pentium gained AVX2.
- That an instruction of the newer family of 128 bits leaves the upper halves clear, so that
  only 256-bit code needs `vzeroupper`. It is what the processors' manuals say; the manual was
  not opened.
- NumPy's eight totals, which is from a reading of its source by another, not the source.

**Read whole afterwards, the same day,** and Part 3 mended from them: `rails/src/exact/` (its
`mod.rs`, `rewrite.rs` and the operations of `machine.rs` line by line, the rest by what each is
for), `rails/src/compiled/`, `native/`, `mutate/`, `audit/`, `stat/`, `report.rs`, `limit.rs`,
`lock.rs`, `levels.rs`; `src/debuginfo.rs`; how `src/linker/pdb.rs` places locals; the float half
of `src/codegen/x86_64.rs` and how `src/codegen/disasm.rs` reads it. Found by it:

- Rails takes the program as lowered, so nearly all of this design does not reach it; the row
  that said "checked against the new entry and exit and the new registers" was a guess, and wrong
  for two engines of three.
- The exact engine tells a program its processor has nothing, which the check of the processor
  would refuse.
- Seven places walk every kind of expression. The design said nothing of how arithmetic on
  arrays reaches them.
- A constant in read-only data needs a form of operand the assembler has for three
  instructions.
- `audit`, `report`, `limit`, `lock` and `levels` do not touch math.

**Still not read:** `src/linker/pdb.rs` beyond how it places locals; `rails/src/exact/`'s
`memory.rs`, `race.rs`, `threads.rs`, `shims.rs` and `host.rs` past what each is for, which is
memory, threads and the system's calls.

## Sources

For arithmetic on arrays and the names of their elements, read on 2026-12-19:

- Odin: <https://odin-lang.org/docs/overview/> and <https://odin-lang.org/docs/faq/> (arithmetic
  on fixed arrays; `xyzw` and `rgba` on arrays of four or fewer).
- C3: <https://c3-lang.org/language-common/vectors/> (element by element, a number widened, the
  two sets of letters never mixed, assignable when no index repeats).
- The shading languages: <https://www.opengl.org/wiki/GLSL_Type> and
  <https://docs.vulkan.org/glsl/latest/chapters/operators.html>.
- Zig: <https://ziglang.org/documentation/master/> (`@Vector`; comparisons give a vector of
  `bool`; a number is not mixed in without `@splat`).
- D: <https://dlang.org/spec/arrays> (`a[] = b[] + c[]` on slices, with a destination).
- Go: <https://go.dev/blog/archsimd>; Rust: <https://doc.rust-lang.org/std/simd/index.html> and
  <https://github.com/rustgd/cgmath> (element names as functions, about 0.6 MB, behind a switch).

For the set of instructions, the check at a program's start and the order of the work, read on
2026-12-19:

- Go: <https://go.dev/wiki/MinimumRequirements> (the named levels, and a program that stops at
  its start on a processor below its level); <https://golang.org/design/40724-register-calling>
  and <https://go.dev/doc/go1.17> (its own calling rules: about 5% faster, 2% smaller, wrappers
  at the edge); <https://tip.golang.org/test/codegen/README?m=text> (tests of the instructions
  written); <https://golang.org/issue/18977> (loops turned round, one program slower).
- LLVM: <https://discourse.llvm.org/t/approaches-to-the-inliner-blowing-up/89971> (callees first;
  no cap on growth); <https://llvm.org/doxygen/structllvm_1_1PostOrderFunctionAttrsPass.html>
  (purity by the same walk); <https://discourse.llvm.org/t/rfc-cmov-vs-branch-optimization/6040>.
- Cranelift: <https://cfallin.org/blog/2022/06/09/cranelift-regalloc2/> and
  <https://cfallin.org/blog/2021/03/15/cranelift-isel-3/> (an allocator run against its check).
- Rust: <https://doc.rust-lang.org/unstable-book/language-features/intrinsics.html> (an intrinsic
  with a body of ordinary code).
- QBE: <https://c9x.me/compile/release/qbe-1.3.html>; CompCert:
  <https://compcert.org/compcert-C.html> (what a small set of optimizations reaches).
- Microsoft: <https://learn.microsoft.com/en-us/cpp/build/prolog-and-epilog> (entry and exit);
  <https://learn.microsoft.com/en-gb/windows-hardware/design/minimum/supported/windows-11-24h2-supported-intel-processors>.
- Intel, the Celeron N5100:
  <https://www.intel.com/content/www/us/en/products/sku/212329/intel-celeron-processor-n5100-4m-cache-up-to-2-80-ghz/specifications.html>
  (SSE4.2 and no AVX, in 2021). Steam's survey: <https://store.steampowered.com/hwsurvey/>.
- Arm's routines, `pow.c`: 0.52 ulp with the fused multiply-add, 0.54 without. musl took them
  (<https://git.musl-libc.org/cgit/musl/log/src/math?showmsg=1>).

For what `std` gains and where functions over slices live, read on 2026-12-19:

- Constants that take their type where used: Go, <https://go.dev/blog/constants>; Odin,
  <https://odin-lang.org/docs/overview> and
  <https://www.gingerbill.org/article/2021/03/07/untyped-types/>; Zig,
  <https://ziglang.org/documentation/master> (`comptime_float`).
- Functions over whole buffers, apart from the math for one number and under its names: C#,
  <https://learn.microsoft.com/dotnet/api/system.numerics.tensors.tensorprimitives>; Swift,
  <https://developer.apple.com/documentation/accelerate/vdsp.md>. Sums in the math module: Nim,
  <https://nim-lang.org/1.4.0/math.html>; Python, <https://docs.python.org/3/library/math.html>.
- Sums in eight totals joined in pairs: NumPy, as read in
  <https://mail.python.org/archives/list/numpy-discussion@python.org/thread/S3DTBFW6IBA2UZKJVVWTRBHDMWB42SB7/>.
- An inverse that gives an optional value: <https://docs.rs/nalgebra/0.20.0/nalgebra/fn.try_inverse.html>.
- The libraries compared: <https://www.w3.org/TR/WGSL/>,
  <https://doc.rust-lang.org/std/primitive.f64.html>, <https://pkg.go.dev/math>,
  <https://pkg.go.dev/math/bits>, <https://pkg.odin-lang.org/core/math>, and C23's additions as
  listed at <https://llvm.googlesource.com/llvm-project/libc/+/refs/heads/main/docs/c23.rst>.

Read in full for "What was checked", 2026-12-19:

- Microsoft: <https://learn.microsoft.com/en-us/cpp/build/prolog-and-epilog> and
  <https://learn.microsoft.com/en-us/cpp/build/exception-handling-x64> (chained unwind
  information; `UWOP_SAVE_NONVOL` "primarily used for shrink-wrapping").
- Java: <https://docs.oracle.com/en/java/javase/21/docs/api/java.base/java/lang/Math.html> and
  <https://docs.oracle.com/en/java/javase/21/docs/api/java.base/java/lang/Double.html>.
- WebAssembly: <https://webassembly.github.io/spec/core/exec/numerics.html>. JavaScript:
  <https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Math/min>.
- Arm's routines, as FreeBSD carries them:
  <https://cgit.freebsd.org/src/tree/contrib/arm-optimized-routines/math>. FreeBSD's own:
  <https://cgit.freebsd.org/src/plain/lib/msun/src/k_sin.c>.
- GCC: <https://gcc.gnu.org/onlinedocs/gcc/Optimize-Options.html>. GLSL:
  <https://registry.khronos.org/OpenGL-Refpages/gl4/html/inverse.xhtml>. glam:
  <https://docs.rs/glam/latest/glam/f32/struct.Mat4.html>.
- C3: <https://c3-lang.org/language-common/vectors/>. Odin: <https://pkg.odin-lang.org/core/math/>.
- Intel, the Pentium Gold G6400:
  <https://www.intel.com/content/www/us/en/products/sku/199288/intel-pentium-gold-g6400-processor-4m-cache-4-00-ghz/specifications.html>.

For floating-point contracts and accurate functions, read for Wave 59 on 2026-12-17:

- Java: the `StrictMath` and `Math` documentation; JEP 306, "Restore Always-Strict Floating-Point
  Semantics"; "Why does we still need StrictMath?" (core-libs-dev, 2022).
- Rust: the `f64` documentation on precision; the `libm` crate.
- Go: the specification on floating-point fusion.
- C23's reserved `cr_` names; the CORE-MATH project (core-math.gitlabpages.inria.fr).
- Arm's optimized-routines (`math/exp.c`, `log.c`, `pow.c`), as in musl; fdlibm's `k_sin.c` and
  `k_cos.c`.
- Glenn Fiedler, "Floating Point Determinism" (gafferongames.com).
- The measurements of "What came before": Strata 1.8.0 on Windows 10, against `msvcrt.dll`.
