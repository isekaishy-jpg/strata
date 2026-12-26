# `kit.camera`: cameras

Reference for Strata `v1.10.5`: what the kit holds and what it expects of its caller. For signatures, settings and edge cases, read the modules in [this folder](.), or run `strata doc` on one (`strata doc kit/camera/boom.str`).

A camera here is a value with a `step`, and what comes out is a `Pose`: a place, a turn and a lens. The kit reads no keys, draws nothing and knows no physics. It is for games in space and in a plane, editors and viewers, maps, films and headsets.

```strata
use kit.camera.boom
use kit.camera.clear
use kit.camera.look
use kit.camera.pose
use kit.camera.shake
use kit.camera.switch
use kit.math.view

up type Eyes = { look: look.Look = look.Look {}, arm: boom.Boom = boom.Boom {}, shown: switch.Switch = switch.Switch {}, hit: shake.Shake = shake.Shake {} }

// How much of a way is free, from 0 to 1. The program's own answer: here there are no walls.
fn free(s: clear.Sweep) -> f64 { return 1.0 }

// Each frame: `mouse` in counts, `wide` the screen's width by its height.
up fn Eyes.frame(e: *Eyes, hero: [3]f64, mouse: [2]f64, wide: f64, dt: f64) -> pose.View {
    e.look.move(mouse)
    let side = free(e.arm.step(hero, e.look.turn(), dt))        // out to the shoulder
    let behind = e.arm.take(free(e.arm.reach(side)))            // and back from it
    let seen = e.shown.step(behind, dt).nudged(e.hit.step(dt))
    return seen.view(view.VULKAN.reversed(), wide)              // for the graphics card
}
```

[`examples/camera_min.str`](../../examples/camera_min.str) is the least program. [`examples/camera_lab.str`](../../examples/camera_lab.str) has eleven cameras in a small world, one to a key, joined to `kit.physics`.

1. [What it promises](#what-it-promises)
2. [Which one to use](#which-one-to-use)
3. [Walls and feet: what the program answers](#walls-and-feet-what-the-program-answers)
4. [Frames and ticks](#frames-and-ticks)
5. [From one camera to another](#from-one-camera-to-another)
6. [Conventions](#conventions)
7. [Modules](#modules): [what all share](#what-all-share), [cameras](#cameras), [through somebody's eyes](#through-somebodys-eyes), [a plane](#a-plane), [the picture](#the-picture), [places and walls](#places-and-walls), [glass and film](#glass-and-film), [several pictures](#several-pictures)
8. [What it costs](#what-it-costs)
9. [What is not here](#what-is-not-here)
10. [Working on the kit](#working-on-the-kit)

## What it promises

- **Nearly the same path at any frame rate.** What follows is worked out exactly, taking what it follows to have gone in a straight line since the last frame. Between 30 and 240 frames a second the tested path of `chase` differs by less than a thousandth of a length, that of `boom` by 0.012, and that of `fly`, the most, by 0.06. The same steps give the same bits.
- **What the hand does is done in that frame, whole.** The mouse is never smoothed. What turns a camera by itself waits after the hand let go, and stops when it takes hold again.
- **Nothing leaps without a cut**, with one exception: where a wall comes between, the camera comes in at once, since the other choice is to show the inside of the wall. It goes out again softly. For what may be seen through, `sooner` has it come in softly too.
- **A cut is said.** On a spawn or a teleport call `cut`. It starts the part anew and `Pose.cuts` counts it, for a renderer that keeps something of the last frame.
- **What is not finite stops at the door.** A NaN in a place, a turn or a `dt` changes nothing, and the last good pose stays.
- **Nothing takes memory in a frame**, and only `rail.Rail`, `placed.Run` and `bounds.Room` have any, taken when made and given back by `free`. The rest are plain values: to save a camera, copy it.
- **Nothing is fed back.** A shake is laid over the pose that is shown (`Pose.nudged`) and never goes into the one that is stepped.
- **Any up, any convention**, metres or centimetres.
- **What is a matter of taste is a setting**, a field with its default and its unit in the comment beside it. The defaults are where to begin, not what the kit insists on: a program changes them, puts parts together as it likes, or writes a camera of its own that gives a `Pose`.
- **What makes people ill can be turned down in one place**, `comfort`, if the program asks it.

## Which one to use

| To | Use |
|---|---|
| See through somebody's eyes | `look`; where the ground is rough `eye.steady`, or `eye.step` for a mover that says how far it stepped up |
| See somebody from behind or over a shoulder | `look`, `boom` |
| Lock on to an opponent, frame two who talk | `frame.pair` |
| Keep several in the picture | `frame.group` |
| Follow a car, a plane, a fish | `chase` and `clear` |
| Look down on a world, as in a strategy game | `ground` |
| Turn a model about, on a screen or a globe | `orbit`, and `frame.fit` to see all of it |
| Fly about in an editor | `fly` |
| Scroll a flat game | `flat`, `flat.window`, `bounds` |
| Scroll and zoom a map or a canvas | `flat`, `flat.flight` |
| Set cameras up in a level: on a stand, a track, a crane | `placed` |
| Move along a path | `rail` |
| Frame a person as films do | `shot`; `shot.score` to choose between several |
| Shake, bob, dip, recoil | `shake`, `eye.gait`, `eye.land`, `Look.kick` |
| Match a real camera | `lens.film`, `lens.focus`, `lens.exposure`; `lens.bend` for one that was measured |
| See very wide, 100 degrees and more | `view.curved`; all round at once `view.round` |
| Look as drawings do: isometric, slanted, a plan on which houses stand | `view.drawing`; `lens.flat` for any other angles |
| Draw for a headset, a mirror, a portal, a cube, shadows, a split screen | `view.pair`, `view.mirror`, `view.cube`, `view.slice`, `view.split` |
| Write one nobody thought of | `pose`, `kit.math.spring`, and whichever parts fit |

Where more than one would do:

| Use | And not |
|---|---|
| `boom` behind somebody on foot | `chase`, which turns with what it follows and not with the hand |
| `ground` over a world | `orbit`, which has no land, edges or push |
| `frame.fit` when everything is to be seen now | `frame.zone`, which lets the subject move a little before it stirs |
| `kit.math.spring` to follow | `x += (to - x) * 0.1`, which is another camera at every frame rate |
| `shake.Shake` for blows | `kit.math.wiggle` by hand, unless it never ends, as a boat's |

## Walls and feet: what the program answers

The kit imports `std` and `kit.math` and nothing more. Where the world matters it asks, and the program answers with a number. So any physics will do, or a height map, or a function written in a minute.

**Walls.** A `clear.Sweep` is a ball that goes from one place to another. The answer is how much of the way it got, from 0 to 1. With `kit.physics`:

```strata
use kit.camera.clear
use kit.camera.eye.steady
use kit.camera.pose
use kit.physics.pogo
use kit.physics.world

let WALLS: u32 = 1          // the layers that stop a camera, without the one the hero is on

up fn free(bodies: []world.Body, s: clear.Sweep) -> f64 {
    let hit = world.cast(bodies, world.Capsule { radius: s.radius, half: 0.0 }, s.from, s.to - s.from, 0.0, 0.0, WALLS)
    return if hit == null { 1.0 } else { hit.fraction }
}

// Any pose, kept out of walls between it and what it follows.
up fn kept(bodies: []world.Body, keep: *clear.Clear, wanted: pose.Pose, hero: [3]f64, wide: f64, dt: f64) -> pose.Pose {
    return keep.take(wanted, free(bodies, keep.ask(&wanted, hero, wide)), 0.0, dt)
}

// What a walker's feet did in a tick. 0.58 and 0.33 are how far its eyes are above its middle, standing and crouched.
up fn feet(c: *pogo.Controller) -> steady.Feet {
    let eye = c.eye_pos(0.58, 0.33)
    return steady.Feet { eye, tall: eye.y - c.feet().y, grounded: c.grounded, jumped: c.jumped, lift: c.carrier.y }
}
```

- **Begin where no wall is.** `hero` is the middle of somebody, not their feet: a ball that begins in the ground gets 0, and the camera goes there. `boom` begins `height` above the place it is given.
- **It need not be in the middle of the picture.** The camera comes in along the line to it, so it stays at its place on the screen.
- **A thin post** may be let pass: give `take` the answer to `ask(..).back()` as well, and a `patience`.
- **`clear.feel`** asks for six more ways and turns the camera to the open side before it meets the wall.
- **`Boom.shown`** says how much of the hero to draw once the camera has come too close.

**Land.** `Ground.step(land, dt)` takes how high the land is below what is looked at. `bounds.over` keeps an eye above it.

**Other kits** meet this one by numbers too: the mouse in counts and a stick from -1 to 1 into `look`, pixels into `orbit`, `flat` and `ground`, and the ear of `kit.audio` out of a `Pose` and `Pose.speed`.

## Frames and ticks

**Cameras go by frames.** Where the world goes by ticks, take what is followed between two ticks first, once, and step the camera by the frame's own `dt`. Then turning never waits for a tick and nothing is smoothed twice.

`eye.steady` and `eye.step` alone go by ticks, since they read what the feet did. Their `at(part)` gives the height between two ticks, by the same `part`:

```strata
use kit.camera.eye.steady
use kit.camera.look
use kit.camera.pose

up type Head = { eyes: look.Look = look.Look {}, still: steady.Steady = steady.Steady {}, before: [3]f64 = [0.0; 3], now: [3]f64 = [0.0; 3] }

// Each tick, after the walker has moved.
up fn Head.tick(h: *Head, f: steady.Feet, dt: f64) {
    h.before = h.now
    h.now = f.eye
    _ = h.still.step(f, dt)
}

// Each frame, `part` of a tick after the last one.
up fn Head.frame(h: *Head, mouse: [2]f64, part: f64) -> pose.Pose {
    h.eyes.move(mouse)
    let eye = h.before + (h.now - h.before) * part + [0.0, h.still.at(part), 0.0]
    return pose.Pose { at: eye, turn: h.eyes.turn() }
}
```

## From one camera to another

Which camera is live is the program's `match`. A `Switch` takes the pose of the live one each frame and gives the one to show. Call `over(seconds)` when another becomes live: what was shown goes on moving as it did, and the difference to the new one dies away, so only the new one need be stepped. Calling `over` again half way is no jolt. `along(curve, seconds)` goes by one of `kit.math.ease`'s curves from the pose it had, and `cut` goes at once.

`settings.mix(a, b, share)` goes between two sets of settings of one camera: walking and aiming are two `boom.Settings`.

## Conventions

| What differs | What there is |
|---|---|
| Which way is up, ahead and right, and how long a metre is | `axes`, a `kit.math.axes.Axes`, in whatever makes a pose. The kits' home unless said: y up, z ahead, metres. A pose carries it, and mixing two that differ stops the program |
| Up on a planet, or on a wall | `Look.stand(above)`, `Boom.above`, `Steady.above`. The look turns with it by the shortest way |
| A camera that looks along -z, as in glTF and OpenGL | `pose.from_eye` and `Pose.to_eye`. A `Pose` looks ahead, as a figure in its world does |
| Depth, and which way y goes on the screen | `kit.math.view.Clip`, given to `Pose.view` and nowhere else |
| The field of view | From bottom to top, in radians: `lens.high`; `lens.wide` from side to side, `lens.film.lens` by millimetres, `lens.flat` without perspective |
| A screen wider or higher than was planned | `Lens.keep` |
| Which way the mouse turns | `Look.invert` |
| Pixels | From the left and from the top. `wide` is a screen's width by its height |

Places are `f64`. What goes to the graphics card is `f32` and counted from the eye, `View.at`, so draw the world less that and nothing trembles far from its middle. Lengths the kit chose for the caller, an arm of 3.2 or a ball of 0.2, are metres and are multiplied by `axes.metre`.

## Modules

A module has the main thing of its name, and the folder beside it the detail: `use kit.camera.frame.zone`. The tables name what one looks for first, not everything.

### What all share

| Module | What it holds |
|---|---|
| `kit.camera.pose` | `Pose`: `at`, `looking`, `ahead`, `subject`; `view` (the matrices), `on_screen`, `from_screen`, `ray` (from a pixel, for picking), `pixel` (how large one is out there), `nudged`, `speed`; `mix` |
| `kit.camera.lens` | `Lens`: `high`, `wide`, `flat`; `zoomed`, `part` (a tile of a large picture), `edges`, `matrix` |
| `kit.camera.nudge` | `Nudge`, what an effect lays over a pose: `add`, `scaled`, `within` |
| `kit.camera.switch` | `Switch`: see [From one camera to another](#from-one-camera-to-another) |
| `kit.camera.settings` | `mix` of any two sets of numbers, and `along` several, as by how far up one looks |
| `kit.camera.shake` | `Shake`: `add` a blow, `blow` for one at a place, `step`; `aimed`, which keeps what is aimed at still |
| `kit.camera.comfort` | `Comfort`, shares from 0 to 1 the program multiplies by, and `STILL`; `rate`, the mouse through a zoomed sight; `edge`, how much to darken the rim while turning |
| `kit.camera.touch` | `Touch`: what fingers did, as a move, a spread and a turn |

### Cameras

| Module | What it holds |
|---|---|
| `kit.camera.look` | `Look`, a hand on a camera: `move` (a mouse), `push` (a stick), `turn`, `walk` (a stick as a way along the ground), `face`, `snap`, `kick`, `toward` and `behind` (by itself), `stand`. `Held` keeps a stick's meaning over a cut |
| `kit.camera.boom` | `Boom`, behind and beside somebody: `step`, `reach`, `take`. `shoulder` from -1 to 1 changes sides. Settings for a jump that leaves the height, a look ahead, a slope |
| `kit.camera.chase` | `Chase`, behind a `Craft`: by the way it goes as well as the way it points, further and wider with speed. `round` looks elsewhere |
| `kit.camera.orbit` | `Orbit`, round a point: `turn`, `slide`, `zoom` to the pointer, `roll`, `about` a place that was clicked, `see` from a side, `window`, `go`, `glide` after the hand let go; and round a globe |
| `kit.camera.fly` | `Fly`, free flight with weight: `go`, `faster` |
| `kit.camera.ground` | `Ground`, over land: `grab` and `drag` (the point stays under the pointer), `push`, `turn`, `zoom`, `step`; `rim` for a pointer at the screen's edge; `seen`, the land in view |
| `kit.camera.rail` | `Rail`, a track through poses: `at` a distance; `Ride`, along it beside a subject, which never leaps where the track passes itself |
| `kit.camera.placed` | `Placed`, a camera as data for a level: `On` a stand, a track or a crane, and what it `Does`; `pick` the live one; `Run` steps it, and `outline` draws it |
| `kit.camera.shot` | `Shot`: a `Size` from a face to a wide view, a side, a height, a tilt; `Line`, which a talk is not filmed across |
| `kit.camera.shot.score` | `of`, how good a view is, and `Choice`, the best of several, which does not flicker |

### Through somebody's eyes

| Module | What it holds |
|---|---|
| `kit.camera.eye.steady` | `Steady`: rough ground, lips and stairs taken from the eye, jumps, falls and lifts left in it, a crouch made soft |
| `kit.camera.eye.step` | `Steps`: only steps, for a mover that says how far it stepped up |
| `kit.camera.eye.gait` | `Gait`: the bob of a walk by the way gone, and which `Foot` came down |
| `kit.camera.eye.land` | `Body`: the dip of a landing, a lean into a turn |

### A plane

| Module | What it holds |
|---|---|
| `kit.camera.flat` | `Flat`: `to_world`, `to_screen`, `view`, `box`; `slide`, `zoom` to the pointer, `spin`, `touch`, `stepped`, `fit`; `at_pixels` for pixel art, `layer` for depth |
| `kit.camera.flat.window` | `Window`: a `Subject` that may move a little before the picture does, `Lead`, landings |
| `kit.camera.flat.flight` | `Flight`: out, over and in again, as maps do |

### The picture

| Module | What it holds |
|---|---|
| `kit.camera.frame.fit` | `points`, `box`, `balls`: the nearest from which all is seen, exact, with `Margins` for panels |
| `kit.camera.frame.zone` | `Zone`: a subject kept at a place on the screen, by turning or by moving; `Ahead`, where it will be |
| `kit.camera.frame.group` | `Group` of `Member`s with weights, which come and go softly |
| `kit.camera.frame.pair` | `seen`, two at two places of the screen; `Lock`, past one at the other |
| `kit.camera.frame.guide` | `thirds`, `golden`, `cross`, `safe`, `bars`, to be drawn |

### Places and walls

| Module | What it holds |
|---|---|
| `kit.camera.clear` | `Sweep`, `Clear`, `Out`: see [Walls and feet](#walls-and-feet-what-the-program-answers) |
| `kit.camera.clear.feel` | `Feel`: a turn to the open side in time |
| `kit.camera.bounds` | `in_box`, `in_ball`, `picture` (all of it within a room), `over` the land; `Room`, by an outline |
| `kit.camera.zone` | `Zone`: how much one is within an area, from 0 to 1, for settings that change by the place |

### Glass and film

| Module | What it holds |
|---|---|
| `kit.camera.lens.film` | `Film` by name, `lens` and `focal`; `Gate`, how a picture of one shape lies on one of another; `slid`, a shift lens |
| `kit.camera.lens.focus` | `Glass`: `sharp` from where to where, `blur`; `Pull`, focus that follows; `dolly`, nearer and wider at once |
| `kit.camera.lens.exposure` | `ev`, `seconds`, `scale`; `Meter`, an eye that gets used to the light |
| `kit.camera.lens.bend` | `Camera` with a `Bend`, OpenCV's two models: `pixel` and `way`, there and back; `around`, the straight lens that holds it |

### Several pictures

| Module | What it holds |
|---|---|
| `kit.camera.view.pair` | Two eyes: `on_screen`, `by_angles` and `at_eye` as headsets give them, `both` for one test of what is in sight |
| `kit.camera.view.cube` | `face`, six pictures all round; `find` and `way` between a way and a place on one |
| `kit.camera.view.mirror` | `of` a mirror, `through` a `Door`; `view` with the nearest plane on the glass |
| `kit.camera.view.slice` | Shadows: `cuts` of the depth, `corners` of a slice, `sun`, which does not shimmer as the eye moves |
| `kit.camera.view.split` | `rooms`, the screen for several; `part`, one picture that parts in two as two go apart |
| `kit.camera.view.round` | A picture all round: `long` as a map is, `folded` as an eight-sided one is, and back |
| `kit.camera.view.curved` | `Curved`, very wide pictures that do not smear at the sides: `Panini`, `Cylinder`, `Stereographic` (a little planet too). `across` by the angle from side to side, `pixel` and `way`, `around`, the straight lens that holds it |
| `kit.camera.view.drawing` | `of`, a view by angles without perspective: `ISOMETRIC`, `TWO_TO_ONE`; `slanted`, its matrices with depth running off to a side: `CABINET`, `CAVALIER`, `PLAN`; `on_screen` and `ray` for it |

## What it costs

Nanoseconds a frame, on one machine, by `examples/camera_bench.str`. Some 15 of each are the measuring.

| | ns | | ns |
|---|---|---|---|
| `look`, `boom`, `switch`, `shake` together | 860 | `orbit` | 100 |
| `look` | 95 | `fly` | 60 |
| `boom` | 235 | `ground` | 220 |
| `switch` at rest | 45 | `flat.window` | 80 |
| `shake` | 240 | `frame.zone` | 450 |
| `eye.steady` | 55 | `frame.pair` | 300 |
| `chase` | 590 | `placed` on a crane | 775 |
| `clear`, without the program's answer | 100 | `rail`, beside a subject | 490 |
| `Pose.view` | 200 | `frame.fit`, a point | 4 |

The four together are a twenty-thousandth of a frame at 60 a second; the program's sweeps cost more. Two thirds of what `look` takes are sines and cosines.

**A program holds what it calls.** The least use of one module adds from nothing to 34 KB; `placed`, which holds stands, tracks and cranes, 62. [`tests/measure/kit_camera.str`](../../tests/measure/kit_camera.str) has each module's limit.

## What is not here

| | Is in |
|---|---|
| Matrices, what is in sight, springs, smooth chance, curves of easing | `kit.math`: `view`, `shape.cull`, `spring`, `wiggle`, `ease` |
| Keys, mice and sticks | `kit.window`; `look` takes the numbers |
| Blur, depth of field, a darkened rim | The renderer. The numbers are here |
| Reading a camera that is plugged in | No kit yet |

**Left to the program**, on purpose: helping a player's aim, which is a rule of the game; which camera is live; the projections and tiles of maps; handles that move things in an editor.

**Refused**, though others have it:

- **A tree or list of camera objects with priorities.** Which one is live is a `match`, which says it where it is read.
- **Smoothing by a share a frame**, and smoothing the mouse.
- **A camera that reads keys**, or calls the physics itself.
- **A second way to look at something.** The `look` is two angles about an up, so it is level for ever; what must roll holds a `Quat`.

## Working on the kit

- **The kit imports `std`, `kit.math` and itself.** What joins it to another kit belongs in the program, or in a kit made of several.
- **A folder's module imports the one it is named after, never the other way.**
- **A new camera is a value with `step` and `cut`**, takes `dt` last, follows by `kit.math.spring`, and joins the promises in [`kit/tests/camera_all.str`](../tests/camera_all.str): the same path at 30, 60 and 240 frames a second, no leap, NaN, a copy put back, every convention.
- **[`kit/tests/camera_walk.str`](../tests/camera_walk.str) is the join to `kit.physics`**: lips, ramps, stairs, a low roof, a lift, a corridor of pillars.
- **A number that two good games would want different is a field**, tried in [`kit/tests/camera_set.str`](../tests/camera_set.str). What only makes a curve a curve, or keeps from dividing by 0, stays in the code.
- **Numbers do not say how a camera feels.** Try it in `camera_lab`. `--check` runs each without a window and says if one leapt or stood in a wall; with a folder it saves a picture of each.

```powershell
strata test kit/strata.toml --profile camera
strata run tests/measure/kit_camera.str
strata run examples/camera_lab.str -- --check
```
