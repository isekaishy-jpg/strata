# `kit.math`: mathematics

Reference for Strata `v1.10.0`: what the kit holds and what it expects of its caller. For signatures, bounds and edge cases, read the modules in [this folder](.), or run `strata doc` on one (`strata doc kit/math/quat.str`).

The kit starts where `std.math` and `std.vmath` end. Vectors and matrices up to 4 a side are `std.math`'s: a place is a `[3]f32` or `[3]f64`, a matrix a `[4][4]f32`, and the kit adds no type for them.

```strata
use std.fmt
use kit.math.quat
use kit.math.solve.root

up fn main() -> i64 {
    // A quarter turn about z takes x to y.
    let turn = quat.Quat.about([0.0, 0.0, 1.0], 1.5707963267948966)
    let p = turn.rotate([1.0, 0.0, 0.0])
    fmt.println("{:.3} {:.3} {:.3}", p[0], p[1], p[2])
    // Where a sum of two powers is 0, if it is between 1 and 2.
    let x = root.between(fn(x: f64) -> f64 { return x * x * x - x - 1.0 }, 1.0, 2.0)
    if x != null { fmt.println("{:.6}", x) }
    return 0
}
```

1. [What it promises](#what-it-promises)
2. [Which one to use](#which-one-to-use)
3. [Conventions](#conventions)
4. [Giving a function](#giving-a-function)
5. [Modules](#modules): [places](#places-turns-and-cameras), [shapes](#shapes), [curves](#curves), [numbers](#numbers), [equations](#equations), [solving](#solving), [signals](#signals), [special functions](#special-functions), [statistics](#statistics)
6. [What it costs](#what-it-costs)
7. [What is not here](#what-is-not-here)
8. [Working on the kit](#working-on-the-kit)

## What it promises

- **The same bits everywhere**: in every build, on every machine, on any number of threads, and while compiling.
- **A function says how near it is**, in its comment, or takes how near it should be.
- **No answer is null**, never a number that looks like one. A NaN goes through. Sizes that do not fit are the caller's mistake, and stop the program.
- **Small things take no memory.** What is of any size takes an allocator, and what holds memory has `free`.
- **One function for `f32`, `f64` and eight side by side**, where the work is the same: `Quat[f32]`, `Quat[[8]f32]`. One and eight give the same bits.
- **A range or box has its start and not its end**, so that boxes side by side share no point.
- **Chance goes by a seed.** The same seed gives the same result.
- **Angles are in radians, lengths in what the caller uses.** Which way is up is only `axes`' matter and a camera's depth only `view`'s.
- **A program pays for the modules it imports, and in them for what it calls.** There is no module that imports them all.

## Which one to use

Where more than one would do:

| To | Use | And not |
|---|---|---|
| Hold a turn | `quat.Quat` | `euler`, which is for people and files |
| Blend many places and turns | `dualquat.blend` | matrices, which thin what they carry |
| Join places with uneven scales | matrices | `Trs`, which cannot hold a shear |
| Take a model from one tool to another | `axes.change` | turning and scaling by hand |
| Go through points without loops | `Spline.through` | `Spline.natural`, unless the bend may not jump |
| Find a value between those of a list | `table.Table`, `Way.Monotone` | `Way.Akima`, unless a little past them is no harm |
| Tell which side of a line a point is on | `side.side2` | a product and an epsilon |
| Fill an outline with triangles | `triangulate.outline` | `kit.vector.tess`, which is for drawing with soft edges |
| Move an outline in | `boolean.grow`, corners as asked | `Skeleton.inset`, unless corners must stay sharp or many distances are wanted |
| Count money | `number.decimal` | `number.fixed`, which has no tenths |
| Add in any order and get the same sum | `number.fixed` | floats |
| Get more digits than an `f64` | `number.pair`, 32 of them | `number.real`, unless more are needed |
| Get a slope | `number.dual` | `solve.slope`, unless only values are to be had |
| Solve a square system | `linear.Cholesky` if its own mirror and positive, else `Lu` | an inverse, slower and further off |
| Fit more equations than unknowns | `least.solve` | `svd`, five to ten times as slow |
| Solve one that is nearly all 0 | `sparse.Ldl` or `sparse.Lu` | `sparse.steady` and `any`, until it has hundreds of thousands of rows |
| Find where a function is 0 | `root.between` | `root.by_slope`, unless it takes a `Dual` |
| Find where one is least | `minimum.few` or `downhill` with slopes, `simplex` without | `global`, unless it has many hollows |
| Follow a goal in a game or a menu | `spring.Spring` | `ease.Spring`, a curve from 0 to 1 that only looks like one |
| Step a game | `motion.push` | `motion.Path`, which chooses its own steps |
| Keep an orbit's energy | `motion.paired` | `motion.push` |
| Compare two sets of measurements | `compare.two` | `rank.two`, unless a few are wild |
| Keep the slowest in a thousand of a stream | `histogram.Histogram` for whole numbers, with a promised error | `running.Shares`, for floats |

## Conventions

Matrices are columns with the vector on the right: `math.mul(lens, eye)` does `eye` first, and `a.mul(b)` of turns and places does `b` first. A positive turn about z takes x to y. A quaternion is `x, y, z, w`; `Quat.from_wxyz` and `to_wxyz` are for the others.

**`axes` says a tool's convention as a value**, and takes everything across by it: places, directions, turns, spins, scales, `Trs` and matrices, and in `shape` a `Box` and a `Plane` (`into`). Whether it is right- or left-handed follows from the three. Any other is written the same way.

| | Right | Up | Ahead | Handed | A metre |
|---|---|---|---|---|---|
| `GLTF`, also Godot's models, and `HOME` | -X | +Y | +Z | right | 1 |
| `CAMERA`, glTF's, Godot's and OpenGL's | +X | +Y | -Z | right | 1 |
| `UNITY` | +X | +Y | +Z | left | 1 |
| `UNREAL` | +Y | +Z | +X | left | 100 |
| `BLENDER`, a figure in it | -X | +Z | -Y | right | 1 |

```strata
use kit.math.axes
use kit.math.trs

let ACROSS = axes.change(axes.GLTF, axes.UNREAL)        // worked out while compiling

fn over(joint: trs.Trs[f64]) -> trs.Trs[f64] { return ACROSS.trs(joint) }
```

Where `Change.mirrors` is true the two are mirror images, and a mesh's triangles have to be turned about, and its tangents' signs with them.

**`view` says a graphics interface's**: `VULKAN`, `DIRECT3D`, `METAL`, `WEBGPU`, `OPENGL`. What the eye sees has x to the right, y up, and looks along -z in all of them; pixels count from the top left. `reversed()` keeps depth from 1 at the near end to 0 far away, where a float's steps are finest: choose it where you can.

```strata
use std.math
use kit.math.view

fn whole(from: [3]f32, at: [3]f32, wide: f32) -> [4][4]f32 {
    let clip = view.VULKAN.reversed()
    let lens = view.perspective(clip, 1.0, wide, 0.1, math.INF)     // 1 radian from top to bottom, and no end
    return math.mul(lens, view.look(from, at, [0.0, 1.0, 0.0]))
}
```

Far from a world's start an `f32` place trembles. Keep places in `f64` and hand the card `view.relative(place, eye)`.

## Giving a function

What `solve` works on is any function that takes and gives what is asked, written on the spot if one likes. Where it needs data beside `x`, give the address of your own type with a method by the name in the table. Type and method must be `up`, since a module sees no other's private ones.

| Method | For |
|---|---|
| `at(x)` | nearly all: `root`, `minimum`, `integral`, `cubature`, `slope`, `series`, `global` |
| `slope_at(x, slope) -> value` | `minimum.downhill`, which writes the slopes as well |
| `change(t, y)` | `motion`: how each number of `y` changes |

```strata
use std.fmt
use kit.math.solve.integral

up type Wave = { height: f64, speed: f64 }
up fn Wave.at(w: *Wave, t: f64) -> f64 { return w.height * t * (w.speed - t) }

up fn main() -> i64 {
    let wave = Wave { height: 2.0, speed: 3.0 }
    let area = integral.over(&wave, 0.0, 3.0, 1e-10)
    fmt.println("{:.6}", area.value)
    return 0
}
```

What searches tells how it went: `minimum.End` is `Found`, `Stuck`, `Spent` or `Broken`; `integral.Area`, `slope.Slope` and `series.Limit` say how far `off` they may be.

## Modules

A module has the main thing of its name, and the folder beside it the detail: `use kit.math.shape`, `use kit.math.shape.hull`. The tables name what one looks for first, not everything.

### Places, turns and cameras

| Module | What it holds |
|---|---|
| `kit.math.quat` | `Quat[T]`: `about`, `between`, `mul`, `rotate`, `inverse`, `normalize`, `nlerp`, `slerp`, `angle`, `twist` (what is about one axis, and the rest), `log` and `exp`, `integrate` (by a spin over a time), `to_matrix`, `from_matrix` (of a turn only); `mean` of many. A turn is one long, and nothing checks it |
| `kit.math.trs` | `Trs[T]`, a place `at`, a `turn` and a `size` by axis: `apply`, `undo`, `direction`, `normal`, `mul`, `inverse`, `lerp`, `to_matrix`, `from_matrix` (null where there is shear; `matrix.small.nearest_trs` gives the closest) |
| `kit.math.trs.flat` | `Flat[T]`, the same in a plane, its angle kept as cosine and sine |
| `kit.math.dualquat` | `DualQuat[T]`, a turn and a place that blend: `blend`, `lerp`, `apply`, `from_trs`, `to_screw` |
| `kit.math.axes` | `Axes`, `change(from, to)`, `facing` (the turn that makes a thing look one way), `aim` (by angles to the side, up and in a lean) and `aimed` (back): see [Conventions](#conventions) |
| `kit.math.view` | `perspective`, `orthographic`, `off_centre` (headsets, tiles, mirrors), `jittered`; `look`, `look_along`, `of` (a camera held as any thing is); `inverse_eye`, `inverse_lens`; `to_screen`, `from_screen`, `ray`, `distance` |
| `kit.math.euler` | `to_quat`, `from_quat` and `from_quat_near` in any of 12 `Order`s |
| `kit.math.angle` | `wrap`, `difference`, `lerp`, `toward`, and `mean` and `spread` round the circle |
| `kit.math.ease` | `Ease`, 34 curves from 0 to 1 in one byte, by number or by name; `Bezier` as in CSS, `Spring`, `steps` |
| `kit.math.spring` | `Spring[T]` follows a goal that may move, by the time in which half of the way is done, with or without a bounce, alike at any frame rate; `Turning`, the same for a turn; `damp`, one line of it; `Settle`, a difference that is gone after a given time; `Throw`, a flick |
| `kit.math.wiggle` | `one`, `at`, `rough`: smooth chance over time, about 0, by a seed |
| `kit.math.pack` | In few bits: `direction`, `tangent`, `turn32`, `turn48`, `unorm`, `snorm`, `half`, each with its `from_` |
| `kit.math.constant` | CODATA's constants of 2022 and other people's units, all in SI |

### Shapes

| Module | What it holds |
|---|---|
| `kit.math.shape` | `Box[T, N]`, `Ball`, `Line`, `Ray`, `Plane`, `Capsule`, `Triangle`, `Turned` (a box with a turn), `Cylinder`, `Cone`; `direction`, which way a vector of any length points, null for none |
| `kit.math.shape.nearest` | `on_ball`, `on_triangle` and the rest: the nearest place; `from_box` and the rest: how far, below 0 inside; `lines`, `triangles`, `line_triangle` for pairs |
| `kit.math.shape.cast` | What a ray meets: a function named after each shape, giving a `Hit`; `Slant` for many triangles, eight at a time; `boxes`; and a moving ball, `ball_to_plane`, `ball_to_triangle`, `ball_to_box` |
| `kit.math.shape.convex` | Any two shapes with `furthest(way)`: `between` (how far apart, how deep), `meet`, `cast` (when they first touch). One place on each, not a resting contact |
| `kit.math.shape.side` | `side2`, `side3`, `in_circle`, `in_ball`: -1, 0 or 1, always right |
| `kit.math.shape.cull` | `Frustum`: `sees_ball`, `sees_box`, `holds_box`, `list_balls`, `list_boxes`; blocks of eight |
| `kit.math.shape.bound` | The least `ball`, `turned` box and `rectangle` round points |
| `kit.math.shape.mass` | `Mass`: how heavy, its middle, how hard to turn, of every shape, a mesh or an outline; `join`, `moved`, `axes` |
| `kit.math.shape.fit` | `line`, `plane`, `ball`, `motion`, `affine`, `projective` nearest to points; `..._among` where some do not belong |
| `kit.math.shape.grid` | `cells` a line goes through, `drawn` lines, `ring`s, hexagons (`Hex`) |
| `kit.math.shape.order` | `morton`, `hilbert` and back; `sorted`, near things near in memory |
| `kit.math.shape.polygon` | A ring is a `[][2]T`, to the left; `Outlines` holds several, holes to the right. `area`, `middle`, `turns` (not 0: inside), `convex`, `cut`, `simpler`, `fewer` |
| `kit.math.shape.boolean` | `join`, `common`, `minus`, `either`, `sound` (made not to cross itself), `grow`, `along` a line, `swept`. Corners move to a grid, half a step at most |
| `kit.math.shape.triangulate` | `outline`, `points`, `solid` (tetrahedra), and `Mesh`, step by step, with `refine` |
| `kit.math.shape.hull` | `outline` in a plane, `solid` and `faces` in space |
| `kit.math.shape.partition` | `convex`: an outline in parts that bend one way |
| `kit.math.shape.voronoi` | `cells`, `weighted`, `spread` |
| `kit.math.shape.skeleton` | `of`, then `faces` (a roof) and `inset` |
| `kit.math.shape.visible` | `outline` of what is seen from a place, `sees` |
| `kit.math.shape.crossing` | `two` lines, all of many `lines`, all `boxes` that touch |
| `kit.math.shape.likeness` | How far one strays from another: `lines`, `outlines`, `points`, `leash` |

### Curves

| Module | What it holds |
|---|---|
| `kit.math.curve` | `Curve[N]`, one Bezier piece: `cubic`, `quadratic`, `hermite`; `at`, `tangent`, `bend`, `length`, `place` (by distance), `nearest`, `split`, `box`, `frame` |
| `kit.math.curve.spline` | `Spline[N]` through points: `through`, `natural`, `tight`, `hermite`, open or closed |
| `kit.math.curve.bspline` | `Bspline[N]` near points, with weights (NURBS), and `Sheet`, a surface |
| `kit.math.curve.crossing` | Where a curve meets a `line`, another (`curves`), or `itself` |
| `kit.math.curve.flatten` | `lines` (how many) and `points`: straight, no further off than asked |
| `kit.math.curve.fit` | `through`: curves that follow a drawn line, corners kept |
| `kit.math.curve.table` | `Table` over a list, by a `Way`: `at`, `slope`, `area`, `find`; `Blend`; `grid` of any number of directions |
| `kit.math.curve.scattered` | Between points that stand anyhow: `Net`, quick and straight; `Radial`, smooth |

### Numbers

| Module | What it holds |
|---|---|
| `kit.math.number.big` | `Big`, whole numbers of any size, and `Rational`, fractions of two. Not for keys: its time shows its values |
| `kit.math.number.rational` | `Rational` of two `i64`s, null where one does not fit; `near`, the best fraction for a float |
| `kit.math.number.decimal` | `Decimal`, 34 digits: `parse`, `add`, `mul`, `div`, `round` by a `Round`, `share` (parts that add up) |
| `kit.math.number.fixed` | `Fixed[F]`, an `i64` with `F` bits of fraction |
| `kit.math.number.complex` | `Complex[T]` and its functions |
| `kit.math.number.dual` | `Dual[N]`, a value with its slopes: `slope`, `gradient` |
| `kit.math.number.interval` | `Interval`, a range that holds the answer |
| `kit.math.number.pair` | `Pair`, about 32 digits; `sum` of a list; `two_sum`, `two_mul` |
| `kit.math.number.real` | `Real`, as many bits as asked, each result the nearest there is |
| `kit.math.number.modular` | `Modulus`: `mul`, `pow`, `inverse`, `sqrt`; `join`, `jacobi`, `bezout` |
| `kit.math.number.prime` | `is_prime`, `next`, `factors`, `below`, `primitive_root`, `log` |
| `kit.math.number.count` | `choices`, `orders`, `factorial` and their kin, null past a `u64`; `next_choice`, `next_order`, each in turn |
| `kit.math.number.permutation` | An order as a row: `sorted`, `apply`, `undo`, `inverse`, `join` |
| `kit.math.number.ulp` | `apart`, `within`, and `errors`, a function against a more exact one |

### Equations

| Module | What it holds |
|---|---|
| `kit.math.matrix` | `Matrix[T]`, a look at numbers that lie somewhere: `new`, `columns`, `rows`, `block`, `mirror` (its transpose), `mul`, `add_mul`. What is written comes first |
| `kit.math.matrix.small` | For 2, 3 and 4 a side, with no memory: `polar`, `svd`, `eigen_symmetric`, `nearest_turn`, `nearest_trs`; `Lu` |
| `kit.math.matrix.linear` | `Lu`, `Cholesky`, `Ldl`: `of`, null where there is no one answer, then `solve`; `doubt`, how many digits are lost |
| `kit.math.matrix.banded` | `three` diagonals, `around`, `Band`, `toeplitz` |
| `kit.math.matrix.least` | `solve`, `ridge` (and small), `fixed` (with rules), `no_less` (none below 0), `Qr` |
| `kit.math.matrix.eigen` | `Symmetric`, `General`, `Schur` |
| `kit.math.matrix.svd` | `Svd`: `rank`, `solve`, `inverse`, `only` (the nearest of fewer directions) |
| `kit.math.matrix.function` | `exp`, `ln`, `sqrt`, `pow` of a matrix |
| `kit.math.matrix.sparse` | `Sparse`; `Ldl`, `Lu` outright; `steady`, `any` by steps, begun by `Rough`; `few` eigenvalues |
| `kit.math.polynomial` | The constant first: `at`, `slope`, `mul`, `divide`, `through`, `real` (its real roots), `roots`, `parts` |
| `kit.math.polynomial.orthogonal` | `Kind`, Legendre's, Chebyshev's and the rest: `at`, `sum`, Gauss' `rule` |
| `kit.math.polynomial.approximate` | A short stand-in for a slow function: `least` (also while compiling), `Series`, `quotient`, `pade` |

Sizes up to some hundreds a side are meant to be quick. Past what fits the processor's caches a library made for it is better.

### Solving

| Module | What it holds |
|---|---|
| `kit.math.solve.root` | `between`, `by_slope`, `near`, `all` in a range, `system` |
| `kit.math.solve.minimum` | `between` of one number; `simplex`, `few`, `downhill`; `within` rules; `fit`, the least sum of squares. The least near where it began |
| `kit.math.solve.global` | The least of all: `crowd`, `cloud`, `cool`, and `proved`, which alone can prove it |
| `kit.math.solve.integral` | `over`, ends without end too; `to_ends` where it is infinite at one; `fixed` for a frame; `swinging`, `past_pole`; `of_values`, `of_points` |
| `kit.math.solve.cubature` | `over` a box, `by_chance`, a `triangle`, a `ball`'s face |
| `kit.math.solve.slope` | `of`, `second`, `each`, `several`, `bends`, from values alone |
| `kit.math.solve.series` | `sum` without end, `fraction` within fraction |
| `kit.math.solve.motion` | `push`, `paired`, `step`, and `Path`: `go`, `until`, `at`, and `stiff` |
| `kit.math.solve.program` | `Program`: straight or bowl-shaped cost within straight limits, whole numbers too. Hundreds, not millions |
| `kit.math.solve.assign` | `least`: each of some to one of others |

### Signals

| Module | What it holds |
|---|---|
| `kit.math.fourier` | `Plan` of any length, `Real` in half the time, `Grid` of several directions, `Zoom` on a part, `one` frequency; `good`, the next quick length. `forward` is not scaled, `back` divides by `n`. A plan has its own room: one for each thread |
| `kit.math.fourier.cosine` | `Plan`: `forward`, `back`, `fourth`, and `lapped`, as sound is packed |
| `kit.math.fourier.convolve` | `whole` at once, `Filter` as a stream without delay, `likeness` of two signals |
| `kit.math.fourier.hankel` | `Plan`, of what depends on the distance alone |

### Special functions

| Module | What it holds |
|---|---|
| `kit.math.special` | `erf`, `gamma`, `lgamma`, `beta`, `digamma`, `normal_cdf`, `normal_quantile`; and what goes wrong written down plainly: `logistic`, `log1p_exp`, `log_sum_exp`, `sin_pi`, `sinc` |
| `kit.math.special.partial` | `gamma_shares`, `beta_shares`, both sides at once, and back: `gamma_place`, `beta_place` |
| `kit.math.special.exponential` | `e1`, `ei`, `li`, `si_ci`, `dawson`, `fresnel`, `lambert` |
| `kit.math.special.zeta` | `zeta`, `hurwitz`, `polygamma`, `polylog`, `debye`, `clausen` |
| `kit.math.special.bessel` | `waves` (J and Y), `growing` (I and K), `ball`, `airy`, `j_zero`, `y_zero` |
| `kit.math.special.elliptic` | `first`, `second`, `third`, whole and `..._to` an angle; `rf` and its kin; `jacobi`, `theta`. They take `m`, not `k` |
| `kit.math.special.harmonic` | `legendre`, `at`, `all`, `turn`; `Light`, light from all sides in 9 colours |
| `kit.math.special.hypergeometric` | `f01`, `f11`, `u`, `f21`, each with how far off it may be |

### Statistics

| Module | What it holds |
|---|---|
| `kit.math.stats` | Of a list: `mean`, `sample_deviation`, `median`, `quantile`, `correlation`, `total`, and with weights `mean_by` and its like. Null for an empty one |
| `kit.math.stats.running` | Of a stream: `Running`, `Shares` (quantiles), `Fading`; two `join` |
| `kit.math.stats.moving` | Of the last so many: `Mean`, `Ends`, `Middle` |
| `kit.math.stats.histogram` | `Histogram`: millions of whole numbers in fixed memory, within a promised error |
| `kit.math.stats.distribution` | The known shapes of chance, `Normal` to `Kolmogorov`: `density`, `below`, `above`, `inverse`, `mean`, `variance`, `fit`; `Cut` to a range |
| `kit.math.stats.multivariate` | `Bell`, `Directions` (principal components), and the densities of shares, counts and spreads |
| `kit.math.stats.density` | `Density`, `Cloud`, `Steps`, `bars`: the shape a list has |
| `kit.math.stats.entropy` | `of`, `beyond`, `apart`, `told`, `moved` |
| `kit.math.stats.compare` | Is a difference real: `two`, `pairs`, `groups`, `each_pair`, `shares`, `bootstrap`, `shuffled`; `needed`, how many to ask; `holm`, for many questions at once |
| `kit.math.stats.rank` | The same by order alone: `two`, `pairs`, `groups`; `spearman`, `kendall` |
| `kit.math.stats.goodness` | Does a list come from such a shape: `steps`, `ends`, `normal`, `counted`, `table`, `four` |
| `kit.math.stats.regress` | `line`, `steady` (against wild ones), `many`, `yes_no`, `counts`, `polynomial`, `rising` |
| `kit.math.stats.growth` | How a cost grows with size: `at_most(sizes, costs, Growth.NLogN)` |

## What it costs

- **A program holds what it reaches.** An unused function, method or table adds nothing to it. An import still costs the build its reading, some 5 ms for a thousand lines: import the module you need.
- **A `match` keeps every arm**, so what is chosen by a value known only when run brings all its cases. `Ease` is one small choice, since it is saved; ways of working that differ much are functions or types of their own.
- **Make a plan once.** `fourier.Plan`, `convolve.Filter`, `Lu` and `Spline` do their work when made. Running a plan or a filter allocates nothing.
- **Eight at a time** is several times as quick as one by one: hold `Quat[[8]f32]`, `Box[[8]f32, 3]` and `cull.Balls`, and turn points into rows with `math.transpose`.

## What is not here

| | Is in |
|---|---|
| Elementary functions, vectors, matrices up to 4 a side | `std.math`; over slices `std.vmath` |
| Random numbers, shuffles, picks by weight | `std.rand`, `kit.random` |
| Noise in a plane or in space, points spread evenly | `kit.procgen` |
| Trees of boxes and points, graphs | `kit.ds` |
| Filters for sound | `kit.audio.filter` |
| Filling and stroking curves for drawing | `kit.vector` |
| Meshes and their files | `kit.model` |
| Keys and anything secret | `kit.crypto` |

Not in any kit yet: wavelets, windows for a signal, and solids joined or cut. To draw from a distribution, take its `inverse` of a number drawn evenly between 0 and 1.

Left to others, each being a library of its own: algebra with symbols, units as types, places on the Earth, arrays of any number of directions, learning from data, finite elements, control, matrices past the caches or on a graphics card, and trimmed surfaces. Left out as rare: Mathieu's, Coulomb's, Struve's and Kelvin's functions, and triangulations on a ball or without borders.

## Working on the kit

- **The kit imports `std` and itself, and no other kit.** Others build on it.
- **A folder's module imports the one it is named after, never the other way.** What needs more lives in the module that has more: fractions of large numbers are in `number.big`, the nearest `Trs` in `matrix.small`.
- **No table of functions**, which would keep every function in it in every program.
- **An `assert` at a module's top runs in every build that imports it.** A long check goes in a test.
- **Hard values are ordinary cases**: very large, very small, 0, equal, in one line, NaN. A result a float can hold is not lost on the way to it.
- **A test measures against something more exact**: `number.pair`, `number.big` or `number.real` with `ulp.errors`, or a published table.

```powershell
cd kit
strata test --profile math
```

runs every module's tests in both builds. From the repository's folder,

```powershell
strata run tests/measure/kit_math.str -- strata.exe
```

builds a small program with each module, holds its size to a limit, and checks what the modules import.
