# Math in Strata

[Strata](../README.md) · [Language reference](../REFERENCE.md) · [Specification](../SPEC.md) · [Benchmarks](benchmarks.md)

What Strata's numbers, vectors and matrices do, and every function there is for them, as built in Strata `v1.11.0`. The functions are in `std.math`, those for a number's bits in `std.bits`, and those over slices in `std.vmath`. Each function's own comment has its details; `strata doc` shows them.

~~~strata
use std.fmt
use std.math

type Ball = { place: [3]f32, speed: [3]f32 }

up fn main() -> i64 {
    var ball = Ball { place: [0.0, 2.0, 0.0], speed: [1.0, 0.0, 0.5] }
    let down: [3]f32 = [0.0, -9.8, 0.0]
    loop _ in 0..60 {
        ball.speed += down * (1.0 / 60.0)
        ball.place += ball.speed * (1.0 / 60.0)
    }
    fmt.println("{:.3} {:.3} {:.3}", ball.place.x, ball.place.y, ball.place.z)
    return 0
}
~~~

## What a program is promised

**The same bits everywhere.** Every floating-point operation and every function here gives the same bits on every machine, in an optimized build and a `--debug` one, and when worked out while compiling. A replay, a game kept in step across machines, a table made when compiling and a test's expected output hold everywhere. SPEC.md, "Floating point", states the contract and what keeps it.

**Arithmetic is done as written.** `a + b + c` is `(a + b) + c`. The compiler never changes which values an operation combines or in what order, and never fuses `a * b + c` into one operation. `math.fma(a, b, c)` is the fused one, asked for by name.

**Within 1 ulp.** An *ulp* is the gap between a float and the next one. Every default function is within one of the exact result, for every argument; the measured errors are [below](#how-close-each-function-is). Three more things always hold: a result is in its function's range (`sin` never leaves -1 to 1), a function keeps its symmetry (`sin(-x)` is `-sin(x)`), and the result is exact where the exact one is a float (`exp(0.0)` is 1).

**Special arguments** give what C's Annex F says, which other languages agree with: `pow(1.0, NAN)` is 1, `atan2(0.0, -0.0)` is π.

**A later version may give other bits.** A function may be made more accurate or faster, and its last digit may move. Each change is named in the Progress Log of [ROADMAP.md](../ROADMAP.md). In every version the function gives the same bits on every machine.

## Numbers

`f64` and `f32` are IEEE 754's 64- and 32-bit floats. `+`, `-`, `*`, `/`, `math.sqrt` and a cast to a float give the exact result rounded to the nearest, ties to even. An `f32` is rounded to 32 bits at every step. Very small numbers are worked out exactly; none is flushed to zero.

**A constant takes its type where it is used.** `math.PI`, `math.INF` and `2.0` are `f32` beside an `f32` and `f64` beside an `f64`, and so is a `let` of your own with no type written. Where nothing says, a float is an `f64`: write `math.sin(0.5 as f32)` for the other.

| Cast | Gives |
| --- | --- |
| A float to a whole number | Toward zero, stopping at the type's limits: `-2.9 as i32` is -2, `300.7 as u8` is 255, `1e30 as i64` is the largest `i64`. A NaN gives 0 |
| A whole number to a float, an `f64` to an `f32` | The nearest |
| An array of numbers to one of another type | Each element so: `v as [3]f64` |

### NaN

A NaN is one value. It equals nothing, itself included, also inside a record or an array.

- `min`, `max` and `clamp` let a NaN through, whichever argument it is, and take `-0.0` as below `0.0`. `min_num` and `max_num` pass over a NaN and give the other argument.
- `cmp.compare` orders every float: `-0.0` before `0.0`, and a NaN after everything. So `sort.sort(xs, cmp.compare)` sorts floats that hold NaNs.
- Where a float's bits become data (`f64_to_bits`, `std.bin`, a hash), every NaN is the one NaN, `0x7FF8000000000000`, or `0x7FC00000` for an `f32`. Only copying a float's bytes keeps its own.

## Functions of numbers

One name serves every type it makes sense for: `math.sin(x)` for `f32` and `f64`, `math.abs(x)` for any number. An `f32` is worked out in `f64` and rounded once, which gave the nearest `f32` for every argument measured but a few of `cbrt`'s.

| | Functions |
| --- | --- |
| Powers and logarithms | `sqrt` `cbrt` `pow` `hypot` `exp` `exp2` `expm1` `ln` `log2` `log10` `log1p` |
| Angles, in radians | `sin` `cos` `tan` `sin_cos` `asin` `acos` `atan` `atan2` `to_radians` `to_degrees` |
| Hyperbolic | `sinh` `cosh` `tanh` `asinh` `acosh` `atanh` |
| Rounding | `floor` `ceil` `trunc` `round` (a tie away from zero) `round_even` (a tie to the even one) |
| Parts of a float | `modf` `frexp` `ldexp` `copysign` `sign_bit` `next_up` `next_down` `is_nan` `is_inf` `is_finite` |
| Remainders | `fmod` (the sign of `x`, exact), `mod_floor` (the sign of `y`, the nearest float) |
| Any number type | `abs` `sign` `min` `max` `min_num` `max_num` `clamp` `compare` `select` |
| In between | `lerp(a, b, t)`: exactly `a` at 0 and `b` at 1, never turning back, never outside the two |
| In one rounding | `fma(a, b, c)` |
| Constants | `PI` `TAU` `E` `LN2` `LN10` `LOG2E` `LOG10E` `SQRT2` `INF` `NAN`, and for `f64` `EPSILON` `MAX` `MIN_POSITIVE` |
| Limits of a type | `max_of[T]()` `min_of[T]()` `epsilon[T]()` `min_positive[T]()` |
| Bits as a number | `f64_to_bits` `f64_from_bits` `f32_to_bits` `f32_from_bits` |

### Whole numbers

| | Functions |
| --- | --- |
| `?T`, null where the answer does not fit | `checked_add` `checked_sub` `checked_mul` `checked_neg` `next_pow2` |
| Held at the type's limits | `sat_add` `sat_sub` `sat_mul` |
| Rounding down | `div_floor` `mod_floor`: -7 and 2 give -4 and 1, where `/` and `%` give -3 and -1 |
| Powers and roots | `ipow` (stops the program for a negative power) `isqrt` `ilog2` |
| Common factors | `gcd` `lcm` |
| 128 bits | `mul_wide` `div_wide` |

`std.bits` has `popcnt`, `ctz`, `clz`, `reverse` and `is_pow2` for any whole-number type, each counting in the type's own width; `shl` and `shr`, defined for every amount; `rotl` and `rotr`; and `mul_high`, `mul_high_signed`, `div_wide_quotient` and `swap_bytes` for 64 bits.

### Fast versions

A `fast_` function gives up accuracy for time. It is just as deterministic, and one is kept only while it is measured faster than the function it stands beside.

- **`fast_atan(x)`** is within 1.3 ulp and takes about 8 ns where `atan` takes 10 to 14.
- **`fast_lerp(a, b, t)`** is `a + (b - a) * t`, in a fifth of `lerp`'s time. At `t = 1` it may miss `b` by a last digit, to either side. For blending what nobody compares: noise, colours, sound.
- **`fast_powi(x, n)`** raises a float to a whole power by multiplying. Its error grows with the power, up to `n - 1` ulp: measured, 1.3 for a cube and 5 for an eighth power. `math.pow(x, 3.0)` is the accurate one.

## Vectors

A vector is a fixed array of numbers. `[3]f32` is a place, `[4]u8` a colour; there is no other type for one.

~~~strata
use std.cmp
use std.fmt
use std.math

up fn main() -> i64 {
    let a: [3]f64 = [1.0, 2.0, 3.0]
    let b: [3]f64 = [4.0, 5.0, 6.0]
    fmt.println("{}", a * b + 1.0)
    fmt.println("{} {}", math.dot(a, b), math.cross(a, b))
    fmt.println("{} {}", a.zyx, a.xy)
    fmt.println("{}", math.max(a, 2.5))
    fmt.println("{}", math.select(cmp.lt(a, 2.5), a, 0.0))
    return 0
}
~~~

**Operators work element by element**, on two arrays of one length and type or on an array and a number: `p + v * dt`. An operator never combines elements in different places. `==` compares whole arrays and gives one `bool`. The full rules are in SPEC.md, "Arithmetic on arrays".

**Letters name elements** of an array of two to four: `x y z w`, or `r g b a` for a colour. `v.x` is one element, `v.zyx` a new array, and `v.xy = [1.0, 2.0]` sets two.

**A function of `std.math` or `std.cmp` takes an array as it takes a number**, an element at a time, when all its arguments are of one number type: `math.sin(v)`, `math.clamp(v, 0.0, 1.0)`, `cmp.lt(a, b)`. One that gives two results or takes another type besides (`modf`, `ldexp`, `fast_powi`) does not. Neither does a function of your own, which a loop calls.

**These combine a vector's elements:**

| | |
| --- | --- |
| `dot` `sum` | Any length and number type |
| `cross` | Three elements |
| `norm` `normalize` `distance` | How long a vector of floats is, the vector made one long, how far apart two are. A vector of zeros has no direction, and `normalize` gives NaNs for it |
| `min_element` `max_element` `min_index` `max_index` | The least and the greatest, and where the first of them is |

**`sum` and `dot` add in one fixed order**, the same on every machine: eight running totals, the elements dealt to them in turn, joined in pairs at the end. For four elements that is `(1 + 2) + (3 + 4)`, so the last digit may differ from a loop that adds one at a time. Past the eighth, `dot` adds each product by `fma`.

**Comparisons element by element have names:** `lt`, `le`, `gt`, `ge`, `eq` and `ne` give a `[N]bool`. Four things take one:

- `math.select(c, a, b)`, each element from `a` where `c` holds and from `b` where not. Both are worked out.
- `math.any(c)` and `math.all(c)`.
- `bits.mask(c)`, a number with bit `i` set where element `i` holds, for up to 64. Join masks with `&` and `|`, count one with `bits.popcnt`, and walk it with `bits.ctz`.

**A vector with a name and methods of its own** is a distinct array: `type Vec3 = distinct [3]f64`. Something whose `*` is not element by element, a quaternion say, is better a record.

### Written for speed

The compiler works a small array of numbers in one register: eight `f32`, four `f64`, eight `i32` or thirty-two `u8` at once, longer arrays in several. No array is padded for it, and nothing beside one is written.

Arrays that fill whole registers are best: those of four items or more whose bytes are 16, or a multiple of 32, as `[4]f32`, `[8]f32`, `[4]f64`, `[8]i32` and `[32]u8` are. Such an array is one value to the compiler. It stays in its register across an `if`, from one turn of a loop to the next, and to a function that takes one of 16 bytes and back from one that returns one of 16 or 32. One of another length is joined where the work on it stands together, if it is of floats, and worked an item at a time if not. To make use of it:

- Say the work on whole arrays, `a.* + b.* * t`, where it is of arrays. A loop over the items is worked the same way where the compiler can see that no turn waits for another.
- Where many things are worked alike, keep eight side by side: a record of `[8]f32` for each coordinate (`x`, `y`, `z`), not eight records. `kit.ds.bvh` tests eight boxes at once this way, and `kit.math.shape.cull` eight balls or boxes against what a camera can see.
- Give parts of the work names where that reads better (`let d = a[i] * b[i]`): a name costs nothing, and what several use is worked out once.
- Keep whole numbers small where they are to be made floats: `a[i] as [8]f32` is one step for 8 and 16 bits and for `i32`, and an element at a time for `u32`, `i64` and `u64`.
- Compare and join with `bits.mask` rather than looking at each `bool`.
- Whole numbers have one step for the wrapping and bitwise operators, comparisons, `min`, `max` and shifts at every width. `/` and `%`, and `*%` of 64 bits, go an item at a time. So do `+`, `-`, `*` and shifts in a `--debug` program, which checks each.
- Things kept one after another (`[8][3]f32`, eight points) are turned by `math.transpose` into three `[8]f32`, worked side by side and turned back: about half of what working them one at a time takes. Quick are 3 or 4 by 8 of `f32`, 3 or 4 by 4 of `f64`, each way round, and `f32` 4 by 4 and 8 by 8; other sizes move each number by itself.
- Reading single items out of an array, or writing one out by its items, is what costs: it goes between registers one number at a time.

**A loop** is worked several turns at a time, and what is left over one by one, when:

- it is the innermost, counts up by one, is left only at its end and calls nothing that is not written into it;
- each turn stores at its own count (`out[i] = a[i] * gain + b[i]`), or adds to a total of whole numbers or counts. A total of floats goes a turn at a time, since the order of its additions may not change;
- its `if`s only choose a value or whether to add one, and no value is made of the count itself (`a[i] = i as f32`);
- what it writes does not lie over what it reads further on. Two slices or rows given to a function may, so that is asked once before the loop, for up to four pairs; if they do, the loop goes a turn at a time.

A loop that looks for something (`loop i < n && a[i] != x { i += 1 }`) goes an item at a time, and asks once for four whether there are more.

It is the same work as written, bit for bit, and a `--debug` program always goes a turn at a time.

## Matrices

A matrix is an array of its columns, and the vector goes on its right, as in mathematics, GLSL and glTF. `m[c]` is a column and `m[c][r]` an element: the column comes first.

~~~strata
use std.fmt
use std.math

up fn main() -> i64 {
    let m = math.from_rows([[2.0, 0.0, 5.0], [0.0, 2.0, 7.0], [0.0, 0.0, 1.0]])
    let p: [3]f64 = [1.0, 1.0, 1.0]
    let q = math.mul(m, p)
    fmt.println("{} back {}", q, math.mul(math.inverse(m), q))
    return 0
}
~~~

| | |
| --- | --- |
| `mul(a, b)` | A matrix by a matrix or by a vector, of any sizes that fit. `*` on two matrices is refused, since it would be element by element |
| `transpose(m)` `identity[T, N]()` `from_rows(rows)` | Any size; `from_rows` takes them as they read on paper |
| `determinant(m)` `inverse(m)` | Sizes 2, 3 and 4. A matrix with no inverse gives infinities and NaNs: ask `determinant` first where that can happen |

Direct3D's convention is the same numbers turned about: `math.transpose(m)`.

## Slices

`std.vmath` has `std.math`'s functions for slices, under the same names. Where the results go comes first:

~~~strata
use std.fmt
use std.vmath

up fn main() -> i64 {
    var xs: [5]f64 = [0.0, 0.5, 1.0, 1.5, 2.0]
    var out: [5]f64 = [0.0; 5]
    vmath.sin(out[..], xs[..])
    vmath.mul(xs[..], xs[..], out[..])
    fmt.println("{:.6} {:.6}", vmath.sum(xs[..]), vmath.dot(xs[..], out[..]))
    return 0
}
~~~

- It has every function whose arguments and result are numbers of one type, and `add`, `sub`, `mul` and `div`.
- Each item gets the bits the single call gives.
- It works as many items as the shortest slice holds. `out` may be one of the others.
- `sum` and `dot` add in `std.math`'s order, so a slice gives the bits a fixed array of the same items does.
- `min_element`, `max_element`, `min_index` and `max_index` need a slice that is not empty.

## How close each function is

The worst error found, in ulps, over 20,000 arguments in each of several ranges, against exact arithmetic of 80 digits. 0.5 is the best a float can do.

| `f64` | Worst |
| --- | --- |
| `sqrt` `fma` | 0.5, always the nearest |
| `exp` `exp2` `expm1` `ln` `log2` `log10` `log1p` `pow` | 0.51 |
| `cbrt` `hypot` `atan` `atan2` `sinh` `cosh` `tanh` `asinh` `acosh` `atanh` | 0.51 |
| `asin` `acos` | 0.58 |
| `sin` | 0.70 |
| `cos` | 0.77 |
| `tan` | 0.86 |
| `fast_atan` | 1.27 |

For `f32`, `cbrt` reached 0.501 and every other function gave the nearest.

`sin`, `cos` and `tan` hold this for every finite angle, however large. `python -I tools/math_ulp.py --strata <compiler>` measures it again, with `--crt` beside the C runtime's functions. How long each function takes is in [the benchmarks](benchmarks.md#math), beside the C runtime's.

## The processors a program runs on

There is one optimized build and no option that names a processor. Every program needs the instructions of the level called **x86-64-v3**: AVX2, FMA, BMI1 and BMI2, LZCNT, MOVBE, F16C and those beneath them.

| | Has them |
| --- | --- |
| Intel Core | Since the 4th generation, 2013 |
| Intel Pentium and Celeron, desktop | Since 2022. A [Pentium Gold G6400](https://www.intel.com/content/www/us/en/products/sku/199288/intel-pentium-gold-g6400-processor-4m-cache-4-00-ghz/specifications.html) of 2020 does not; a [G7400](https://www.intel.com/content/www/us/en/products/sku/219435/intel-pentium-gold-g7400-processor-6m-cache-3-70-ghz/specifications.html) does |
| Intel's low-power chips | Since 2023. A [Celeron N5100](https://www.intel.com/content/www/us/en/products/sku/212329/intel-celeron-processor-n5100-4m-cache-up-to-2-80-ghz/specifications.html) of 2021 does not; an [N100](https://www.intel.com/content/www/us/en/products/sku/231803/intel-processor-n100-6m-cache-up-to-3-40-ghz/specifications.html) does |
| AMD | Every Ryzen, since 2017, and the [Excavator](https://en.wikipedia.org/wiki/Excavator_(microarchitecture)) processors just before them |
| Windows on Arm | Windows 11 24H2 with its [updates of late 2025](https://techcommunity.microsoft.com/blog/windowsosplatform/windows-on-arm-runs-more-apps-and-games-with-new-prism-update/4475631), which run such programs by translating them |

**A program on a processor without them says so and stops** before `main`: it names what is missing on standard error, or in a message box for a `--gui` program, and exits with 216. A DLL does not load. Code built with `--obj` and linked by another linker cannot ask by itself, so its program calls `cpu.can_run()` first. A program that uses the steps of AES or the product with no carry in `std.cpu` asks for those two as well, and is stopped the same way where they are missing.

The check picks no code. Nothing here chooses its instructions by the processor, which is part of why the bits are the same everywhere. A later version may need more of a processor; that would change a program's speed and where it runs, never its results.
