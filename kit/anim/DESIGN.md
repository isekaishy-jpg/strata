# kit.anim: the design

Worked out with the user on 2026-12-22, for a kit that others can build on: characters and creatures,
machines, faces and crowds, the making of rigs, and values of any kind moved over time. **Nothing here is
built.** The kit as it stands was a quick start; "What becomes of today's kit" says where each part of it
goes. This file lives in the kit while the work lasts. When it is done, what holds goes into the kit's README
and into the comments beside the code, and this file is retired.

Breaking changes are allowed. Anything a function promises is said in its own comment.

1. [What it is for](#what-it-is-for)
2. [The rules of the whole kit](#the-rules-of-the-whole-kit)
3. [Conventions](#conventions), [the modules](#the-modules) and [what a program pays
   for](#what-a-program-pays-for)
4. [What was measured](#what-was-measured)
5. [The core: `rig`, `pose`, `clip`](#the-core)
6. [Playing: `player`, `graph`](#playing)
7. [Mending a pose: `solve`](#mending-a-pose-solve)
8. [Making a rig: `setup`](#making-a-rig-setup)
9. [`matching`, `face`, `skin`, `value`, `crowd`, `draw`, `file`](#motion-matching)
10. [What becomes of today's kit](#what-becomes-of-todays-kit)
11. [The order of the work](#the-order-of-the-work)
12. [How it is tested and timed](#how-it-is-tested-and-timed)
13. [Chosen, refused, left out](#chosen-refused-left-out)
14. [How complete it is](#how-complete-it-is)
15. [Sources](#sources)

## What it is for

| Someone who wants to | needs |
|---|---|
| play an animation from a file | `file/source`, `player` |
| have a character walk, run, jump, aim | `graph`, `pose/space`, `solve/foot`, `solve/aim` |
| move a tween, a spring or a sprite | `value` and nothing else |
| make a rig for a mesh that has none | `setup` |
| use one character's animations on another | `rig/humanoid`, `rig/retarget` |
| have many characters at once | `crowd`, `rig/lod`, `skin/bake` |
| play over a network, or go back and replay | `graph/run` saved and put back, `pose/packed` |
| hold hands on a weapon, feet on a slope | IK bones, `solve` |
| walk a spider or a robot that has no clips | `solve/gait` |
| show a body from a headset and two hands | `solve/tracked` |
| animate flat characters made of pieces | the same rigs and clips, and `skin/cutout` |
| write a tool or an editor | everything: no part hides what it did |

A newcomer meets five modules: `file/source`, `rig`, `clip`, `pose`, `player`.

```strata
use kit.model.gltf
use kit.anim.file.source
use kit.anim.player

let file = try gltf.open("hero.glb", alloc)
let model = try source.load(&file, alloc)
var hero = player.Player.new(alloc, &model.rigs[0])
hero.play(model.clip("walk"), 0.2)      // over a fifth of a second

// each frame
let step = hero.step(dt)                // where the root went, what was crossed
hero.pose(&pose)                        // where every joint is
```

## The rules of the whole kit

1. **What is shared never changes; what changes is small.** A `Rig`, `Clip`, `Graph` or `Setup` is built once
   and only read, by any number of characters on any threads. A character has its own `Player` or `Run`.
2. **Stepping and posing are two calls.** `step` moves time, chooses states, finds events and root motion: a
   little work, and what the game's rules depend on. `pose` works out the joints: nearly all the cost, and
   only for the eye. A character nobody sees is stepped and not posed. A `pose` never changes what a later
   `step` gives. When a character is posed again after frames without, a change under way is dropped and its
   springs start at rest: old motion is not carried over the gap.
3. **The same bits everywhere.** Strata promises it of floats, and the kit keeps it: the same steps give the
   same bits on every machine, in every build, on any number of threads. No clock is read, no address or order
   of a map decides anything, and chance comes from a seed the caller gives.
4. **Nothing is allocated in a frame.** What a character needs is known from its rig and graph, and taken when
   it is made. A function that needs room while it works says so and takes it from the caller.
5. **Nothing fails without a word.** What is made from a file or by a caller gives an error that names the
   joint, clip, line or key. What runs each frame cannot fail on data that was built. A solver says how far it
   missed. An event is never lost.
6. **One number for a joint.** Parents come before children. Files and names are turned into it once, on
   loading. `Joint` is a type of its own, so a vertex number cannot be given for one.
7. **32-bit poses, 64-bit time.** Joints are `f32` in the character's own space, where they are a third of a
   micrometre from `f64` at worst in a rig of 64 joints (measured). Where the character stands in the world is
   the caller's. Times are `f64` seconds.
8. **No convention is assumed.** A rig carries its own (`kit.math.axes`): which way is up, ahead and right,
   and how long a metre is. Right- and left-handed both work, and one call takes everything to another. See
   [Conventions](#conventions). A default that is a length is a part of the rig's height.
9. **No callbacks and no hidden calls.** Where the kit needs the world, as a foot needs the ground, it gives
   the questions, the caller answers them all together, and the next call takes the answers. So any physics
   will do, and any threads, reader of files or renderer. Interfaces (`Source`, `skin.Meshes`, `setup.Avatar`)
   are asked while loading and never in a frame.
10. **Weights go from 0 to 1 and mean the same everywhere**: 0 leaves the pose to the bit, 1 is all of it.
11. **NaN stops at the door.** Loading, building and binding refuse values that are not finite. In a frame, a
    caller's number that is not finite is refused where it enters, and the last good one stays.

## Conventions

Skeletons go between tools and engines that disagree on nearly everything. What the kit does about each:

| What differs | What there is |
|---|---|
| Up, ahead, right- or left-handed, metres or centimetres | `Rig.axes`. `rig.into(axes)`, `clip.into(axes)`, and `load_into` when reading, all by one `kit.math.axes.Change`: rest pose, bind matrices, sockets, keys, root motion, morphs, limits, colliders, gravity. It says whether triangles must be turned about |
| Joints' own axes, along x in one tool and along y in another | `rig/retarget` and `rig/mirror` work whatever they are; `setup/orient` sets them by a rule |
| Joints' names | `rig/humanoid`: VRM's, Mixamo's, Unreal's, Blender's, Biped's, or a list of one's own. `names(rig, to)` writes them in another's |
| Left and right in names | `rig/mirror`: `Left`, `_l`, `.L`, and by place |
| Arms out or arms down at rest | `Map.align` in `rig/retarget` |
| A quaternion's order, matrices by rows | `Quat.from_wxyz`; `math.transpose` |
| Matrices for the graphics card | `palette`: three rows of four, or columns |
| Three angles, as BVH has them | `kit.math.euler`, by the order the file says |
| Morphs' and mouths' names | `face`: ARKit's, VRM's, Oculus' |
| Frames a second, whole frames or seconds | seconds everywhere; `clip/build` takes keys by frame and rate |
| Where the root's motion is, on the hips or a root joint | `clip/motion` takes either, and `clip/edit` moves it from one to the other |

**A change is made once, on loading, and never in a frame.** A rig, its clips and its skins must have the same
`axes`: binding refuses what does not, as it refuses a clip of another rig. A `setup` is by joints' names and
by the rig's own height, and says its lengths' and directions' `axes`, so one text serves a rig in any
convention.

A file that does not say its axes, as BVH does not, is taken to be in the kits' home (up +Y, ahead +Z,
right-handed, metres) unless the caller says otherwise. `setup/check` finds where that was wrong: it warns
where the feet are not below the head, where the toes do not point ahead, and where a person's height is not
between half a metre and three.

## The modules

A module holds the main thing of its name, and the folder beside it the detail, as `kit.media.codec.exr` and
`exr/` do. `=` stays close to today's code, `~` is worked over, `+` is new. 72 modules: 4, 21 and 47.

```
rig               ~ joints, names, rest pose, sockets, channels
rig/mask          ~ how much each joint takes part
rig/humanoid      + which joint is the hips, a hand, a foot's goal
rig/mirror        + left and right
rig/lod           + how many joints to work at a distance
rig/retarget      ~ one rig's poses and clips on another

pose              ~ where every joint is
pose/mix          ~ blending, masks, additive
pose/space        ~ blends along one or two numbers
pose/inertia      + changing from one motion to another
pose/packed       + small poses for a network, and a history of them

clip              ~ frames of joints, channels, markers, root motion
clip/build        ~ from keys to a clip
clip/sample       = a clip at a time
clip/marker       = events and spans
clip/motion       = where the root goes
clip/edit         + trim, join, mirror, make additive, close a loop
clip/pack         ~ thinning keys, measuring error

player            = one character played from code
player/sync       ~ keeping feet in step
player/sequence   + several clips as one: in, round, out
graph             ~ states, blends, layers, slots
graph/run         ~ one character's place in a graph
graph/text        + a graph as text
graph/trace       + why it is in this state

solve             + a pose and its matrices, turned together
solve/order       + all a character's solvers, one after another
solve/aim         ~ look and point
solve/two_bone    ~ arms and legs
solve/chain       ~ tails, spines, tentacles
solve/foot        ~ planting, slopes, letting go
solve/gait        + steps made without a clip
solve/limit       + how far a joint may turn
solve/body        + a whole body reaching for several goals
solve/tracked     + a body from a head and hands
solve/constraint  + copy, parent, spread a twist
solve/spring      + hair, ears, straps, with colliders
solve/warp        + stride, direction, slope, a place to reach
solve/control     + handles to move a rig by
solve/driver      + one joint's pose moves others
solve/ragdoll     + joints given to physics and taken back

setup             + everything set up for one character, as text
setup/template    + ready skeletons
setup/fit         + a template placed in a mesh
setup/orient      + joints' axes made to agree
setup/weights     + the skin tied to the joints
setup/paint       + weights smoothed, mirrored, copied
setup/check       + what is wrong with a rig, and where

matching          + the best next frame of a motion library
matching/database + that library, built and saved

face              + named expressions
face/viseme       + mouths in time with speech
face/gaze         + eyes and blinking

skin              ~ weights, bounds, skinning on the processor
skin/morph        ~ shapes added to a mesh
skin/dual         + skinning that keeps its volume in a twist
skin/bake         + joints kept in a texture, for crowds
skin/cutout       + flat pieces: which is seen, and which is in front

value/track       + keys of any type
value/tween       ~ from here to there
value/spring      + following a target
value/wiggle      + a tremble, a sway, by a seed
value/marker      + moments and spans with names
value/trajectory  + where a thing was and is heading
value/path        + along a curve
value/timeline    + many things in order
value/flipbook    + frames of a sprite

crowd             + many characters at once
draw              + a skeleton and its goals as lines

file/source       ~ rigs and clips from any reader of files
file/bvh          + motion capture
file/sanim        ~ the kit's own file
```

What others will look for in `kit.math` is there, and in [its reference](../math/README.md): `quat`
(`Quat[T]`), `trs` (`Trs[T]`: a place, a turn and a scale), `dualquat`, `ease` (the curves of `anim`,
`audio.tween` and `ui.anim`, once), `axes` and `pack`. A box is `kit.math.shape`'s. The matrix helpers of
`anim/math.str` are `std.math`'s already.

**It imports `std` and `kit.math`, and no other kit.** Turns and places are what its functions take and give,
so `math` is a part of its language. Everything else is met at a boundary: plain numbers and slices, and for
whole files an interface that anyone's type can fit without naming it.

| What it meets | The boundary |
|---|---|
| A reader of files, `kit.model` or another | `rig.Builder`, `Keys` and `skin`'s vertices, which anyone can fill; `Source` in `file/source` for a whole file at once |
| Threads, `kit.jobs` or another | functions that take a part of the characters |
| Physics | questions and answers, bodies as numbers |
| A path, `kit.nav`'s or another | a list of points |
| A renderer | matrices, vertices and lines in the caller's memory |
| Sound | markers' names and times |

**Kits that belong together are joined above them, in a megakit**
([SPEC.md](../../SPEC.md#projects-workspaces-and-kits)): an engine's own members import `anim`, `model`,
`jobs` and `physics`, join them, and are released as one version that was tried together. A program without an
engine joins two itself, in a line or two, and an example shows it for each pair of ours. A test holds this
kit's imports to the two above.

What stays elsewhere: reading glTF is `kit.model`'s, and `file/source` makes rigs and clips of what any reader
gives. Rigid bodies are `kit.physics`'. Sound's own fades, a value a sample, stay in `kit.audio`. Shaders are
the renderer's.

## What a program pays for

What nothing reaches is not in the program ([measured for
`kit.math`](../math/README.md#what-it-costs)), but a `match` keeps all its arms, and an import is
read whole. As first drawn, 22 of the modules here imported each other in a ring, which the compiler refuses,
and an arm's two bones read 32 others. Drawn again:

| | Reads, of the 72 |
|---|---|
| `value/tween`, `value/track` | none |
| `solve/two_bone` | 4 |
| `skin`, `crowd`, `draw` | 3 |
| `clip` | 5 |
| `file/source` | 7 |
| `player` | 13 |
| `graph/run` | 19 |

1. **A folder's modules import the one they are named after, never the other way.** So `solve` holds only
   `Body`, and what runs all solvers is `solve/order`, for a tool or a character known only from a file. A
   program that knows its character calls the solvers it wants, one after another, and has only those.
2. **What fills another's place comes from outside.** `matching` is no node of a `graph`: it plays into a
   slot, as code does. `ragdoll` says how a body lies, and the caller asks `matching` how to get up.
3. **`setup` knows no solver.** It holds sections of names and numbers, and `read` puts them into a record by
   the names of its fields, found while compiling. Each solver has its own record of settings, and works
   without `setup`. Tried: a name that no field has is given back.
4. **`file/sanim` knows no kind of thing.** It is a box of named parts; `rig`, `clip`, `graph`, `setup` and
   `matching` each write and read their own.
5. **`draw` takes numbers**: a cone, a path, a ball. Each solver's are there to read, and `solve/order` draws
   them all.
6. **`value` imports none of the rest.** Markers and trajectories are there, since clips, sprites and
   timelines all have them.

**Tested**: no ring, by a list of what each module may import; and the size of a program for each line of
[What it is for](#what-it-is-for).

## What was measured

On this machine with Strata 1.9.7, best of nine or more, 64 joints, ns for the whole pose. "By hand" is AVX2
through `rustc`, the same steps, without `fma`.

| | Today's kit | `f32`, joint by joint | `f32`, eight at once | Eight at once, by hand |
|---|---|---|---|---|
| Sample a clip, turn and place keyed every frame | 6,900 | | 910 (16-bit) | 89 |
| Blend two poses | 7,300 | 690 | 495 to 790 | 78 |
| Local pose to matrices | 4,100 | 1,130 | 1,200 to 1,800 | 330 |
| Skin a vertex (10,000 of them), ns each | 108 | 17 | | |

- A frame of 64 joints is 4,608 bytes today, counting each key's time, and 896 as 16-bit numbers.
- `f32` matrices are at most 0.32 micrometres from `f64` ones down the longest chain.
- **The compiler loses most of what eight at once gives** (PERFORMANCE.md 124): in most real code the eight
  are worked one at a time. With three of its causes out of the way in a trial build, blending took 115 ns in
  place of 465, the same bits. The layout below is quicker than today's kit either way, so it does not wait.

Turning between two poses by blending the four numbers and making them one long (*nlerp*), beside the exact
arc (*slerp*), worst error along the way:

| Turn between them | 10° | 30° | 60° | 90° | 120° | 150° |
|---|---|---|---|---|---|---|
| Error | 0.001° | 0.03° | 0.27° | 0.92° | 2.2° | 4.5° |

Two frames of a clip are nearly always under 30° apart. Two poses being blended may be further, and there the
path is as good a choice as the arc: only its speed differs. **So the kit has nlerp alone.** `Quat.slerp` is
in `kit.math.quat` for whoever wants an even turn.

Keeping a turn in fewer bits, worst error over 200,000 at random:

| | 10 bits | 12 bits | 16 bits | Bytes at 16 |
|---|---|---|---|---|
| Four numbers | 0.22° | 0.054° | 0.0034° | 8 |
| Three, `w` worked out | 5.9° | 2.9° | 0.70° | 6 |
| Three, the largest worked out | 0.22° | 0.060° | 0.0035° | 6 |

Leaving out `w` is refused: 0.7° is seen. Leaving out the largest differs from joint to joint, which eight at
once cannot do cheaply. **Clips keep four 16-bit numbers; poses for a network keep the three smallest.**

## The core

### The pieces

`Quat[T]` and `Trs[T]` have one set of functions for one joint (`T` is `f32`) and for eight side by side (`T`
is `[8]f32`), since Strata's operators and `std.math` take either. Tried: both give the same bits.

```strata
up type Quat[T] = { x: T, y: T, z: T, w: T }
up type Trs[T] = { r: Quat[T], t: [3]T, s: [3]T }

up type Joint = distinct i32
up type Eight = Trs[[8]f32]             // joints 8g to 8g + 7
```

Joint `j` is lane `j % 8` of group `j / 8`. The lanes past the last joint hold the pose that changes nothing,
and are worked like the rest: no function has a loop for what is left over.

### `rig`

```strata
up type Use: u8 = | Body | Helper

up type Socket = { name: str, joint: Joint, at: Trs[f32] }
up type Skin = { name: str, joints: []Joint, bind: [][4][4]f32 }

up type Rig = {
    names: []str,
    parent: []Joint,                    // before its child; -1 for a root
    uses: []Use,
    rest: []Eight,
    channels: []str,                    // numbers animated with the joints
    channel_rest: []f32,
    sockets: []Socket,
    skins: []Skin,
    axes: axes.Axes,                    // up, ahead, right, and a metre
    height: f32,                        // of the rest pose, upward
    levels: []i32,                      // joints there are at each level of detail
    id: u64,                            // of the names, parents and axes: what a clip was made for
}
```

- **Building.** `Builder.joint(name, parent, rest) -> Joint` in any order, then `finish(alloc) -> Rig !
  RigErr`. Refused, each naming the joint: two of one name, a parent that is not there, a loop, a value that
  is not finite, a scale of 0, a turn that is not one long (within 1e-3; nearer ones are made exact). Several
  roots are allowed. `finish` puts the joints in the kit's order and gives the caller the map from its own
  numbers to these.
- **The order.** By level of detail first, parents before children within each. So the joints worked at a
  distance are always the first so many, a group is never half wanted, and there is no second numbering.
- **`find(name) -> ?Joint`** is a hash, for loading. Nothing in a frame goes by name.
- **IK bones are joints whose use is `Helper`.** They are kept, sampled, blended and saved as any joint is,
  and never belong to a skin (refused on building). A helper is blended in the space of its parent, so the
  parent chooses what it keeps to: a foot's goal under the root, the off hand's goal under the weapon.
  `clip/edit.reparent` moves one to another parent with its motion kept.
- **A channel is a number animated along with the joints**: a morph shape's weight, how firmly a foot is
  planted, how far a visor is open. It has a rest value, is sampled and blended as joints are, and is what
  `skin/morph`, `face`, `solve` and the game read.
- **Sockets** are places on a joint: a scabbard, a camera. `pose.socket(&rig, model, i) -> [4][4]f32`.
- **Scale.** Each joint may be scaled, unevenly too. A joint under an uneven scale is sheared, and the
  matrices carry that exactly. Taking a turn from a sheared matrix is what solvers must not do (BUG 414): the
  turn of a joint in the model is the product of the turns down to it, kept apart from the matrices.
  `setup/check` warns of uneven scale on a joint with children.

### `rig/mask`

A weight for each joint and channel, `[][8]f32`. `Mask.new(&rig, all)`, `joint(j, w)`, `branch(j, w)`,
`branch_fading(j, w, joints)` (rising over so many joints, for a spine), `role(...)` by `rig/humanoid`,
`invert`, `times`. Names for masks are the `Setup`'s. Where a mask is 0 for all of a group, the group is
skipped.

### `rig/humanoid`

`Role`, a choice: VRM 1.0's humanoid bones, and beside them the helpers' roles: each foot's and hand's goal,
each knee's and elbow's hint, the look target, a prop in each hand.

- `Humanoid.guess(&rig) -> Humanoid` goes by names, knowing the habits of VRM, Mixamo, Unreal, Blender and
  Biped, and then by shape: two like chains under the hips are legs. `set(role, j)` puts one right.
- `missing()` lists what VRM requires and was not found. A wrong guess is caught by `setup/check`: left and
  right must stand on their own sides, a hand must be below an elbow.

### `rig/mirror`

`Mirror.guess(&rig)` pairs joints by name (`Left`/`Right`, `_l`/`_r`, `.L`/`.R`) and then by place.
`mirror(pose, out)` turns a pose about the rig's middle, and works for joints whose axes are not each other's
mirror: a joint's change from rest is mirrored in the model's space and put on its pair, not its raw numbers.
Channels are paired too. Mirrored twice, a pose is itself again within 1e-6.

### `rig/lod`

`levels(&rig, keep, alloc) -> Rig` chooses joints by use, by name and by how little a skin leans on them, and
gives the rig in the order that follows from it. That is done once, before clips are laid out; `clip.on`
brings over those that were. `rig.at(level)` is how many joints to work. The rest stand at rest under their
parents, and `Skin` can be asked for one whose vertices lean only on what is kept (`skin.for_level`), for the
mesh of that distance.

### `rig/retarget`

A pose or clip of one rig on another. Made once: `Map.new(&from, &to, pairs, alloc)`, the pairs by role, by
name, or by hand; a chain may have more or fewer joints on one side than the other.

1. **Turns** go by the change from rest in the *model's* space, put on the other's rest pose there, and only
   then made local. So the two rigs' own axes do not matter. (Today it is done in each parent's axes: BUG
   415.) Rest poses that differ, one with arms out and one with arms down, are first brought together:
   `Map.align` turns the target's limbs along the source's, and the pose it makes can be looked at and mended.
2. **A chain of another length** is followed by how far along it a joint is, not by number.
3. **The root and hips** go by the ratio of hip heights, up and along set apart.
4. **Goals**, the helpers and where feet and hands truly were, go to where they should be on the new body: a
   foot stays as far above the ground as it was; two hands stay as far apart, or where the prop says.
5. **Then the solvers** bring limbs to the goals. The caller runs them on what comes out, as on any pose.

`map.pose(from, to)` in a frame; for a whole clip `clip/edit.through`, and then `plant` for its feet. Copying
places outright, or only the root's, can be chosen for each chain.

### `pose`

```strata
up type Pose = {
    joints: []Eight,
    channels: []f32,                    // room for whole eights
    count: i64,                         // joints worked
}

up type Model = {
    at: [][4][4]f32,                    // columns, the last of them the place
    turn: []Quat[f32],                  // the product of the turns, for solvers
}
```

- `Pose.new(alloc, &rig)`, or `Pose.over(memory, &rig)` on memory the caller has. A frame uses a few poses and
  drops them, so `Poses` is a stack of them made once for each thread.
- `to_model(&rig, &pose, &model)` works eight joints' matrices at once and then each by its parent. Matrices,
  not `Trs`, since only they carry shear. `from_model` goes back, for a pose from physics or a file.
- `get(j)`, `set(j, trs)` for one joint. `model.refresh(&rig, &pose, from)` works again what stands below a
  changed joint and nothing else.
- `palette(&rig, &model, skin, out)` gives the matrices a skin is drawn with, as three rows of four (48 bytes)
  or as `[16]f32` columns.

### `pose/mix`

- `blend(a, b, k, mask, out)`: turns by nlerp the short way round, places and scales straight.
- `many(poses, weights, out)`: by weight, whatever they add up to. Each turn is taken on the side of the
  heaviest pose's, so the order given does not matter but for rounding.
- `add(base, delta, k, mask, out)` and `delta_of(pose, reference, out)`: a difference laid on top. Turns
  multiply, places add, scales multiply. Two spaces, by the clip: `Local`, for a breath, and `Model`, for
  aiming, where up must stay up however the hips lean.
- `over(base, layer, k, mask, keep, out)`: a layer on part of the body. `keep` says whether the first joints
  of the part hold their turn from the parent or in the model; with the second, an upper body does not swing
  with the hips of the legs' walk.
- Blending a pose with itself gives it back within one rounding; weight 0 gives the base to the bit.

### `pose/space`

`Line` (points along one number) and `Plane` (points on two). A point is a clip and may say at what speed it
moves.

- `at(x)` and `at(x, y)` give up to three clips and their weights, which add up to 1, by value.
- **A plane is cut into triangles** when it is built, or as the maker says. Outside them the point is moved to
  the *nearest point of the edge* (today it jumps to the nearest sample: BUG 416), so weights never jump.
  Three points on a line or two in one place are refused, naming them.
- The number may be smoothed on the way in with a `value/spring`, by a half-life.
- `rate`: where the clips' speeds are known, how fast to play the blend so that feet keep up with the ground,
  within limits the maker sets.

### `pose/inertia`

Changing from one motion to another. **One way: the pose left behind is not played on.** What it was and how
fast it moved are kept; from these a pose is carried on, slowing down, and blended out with `mix.blend` (*dead
blending*).

- It costs one clip during a change, where a crossfade costs two.
- A change during a change is a change like any other. Nothing piles up, so any may be cut short at any time.
- It cannot overshoot: the pose is always between the new motion and where the old one was heading.
- `leave(last, before, dt)`, then `apply(pose, dt)`. A joint may have its own time, by a mask: hands late,
  hips early.
- Speeds are held to what a body does (30 rad/s by default), so a jump in the old motion is not carried on.
- Known cost, from its author: it can flatten a lively motion a little more than carrying the offset does.

### `pose/packed`

- `pack(pose, bits, out)` and `unpack`: the three smallest of a turn at 10, 12 or 16 bits, places in a box to
  a step the caller sets, only what is not at rest. Against a pose both sides have, only what changed.
- `History`: the last so many poses with their times, in one ring. `at(time)` gives the pose between two, so a
  server can ask where a hand was when a shot was fired.

### `clip`

**A clip is frames, evenly spaced, laid out for one rig.**

```strata
up type Moves: u8 = | Nothing | Turn | TurnPlace | All      // which numbers of a group change

up type Row = { group: i32, moves: Moves, at: i32 }         // where in a frame it stands

up type Clip = {
    name: str,
    rig: u64,                           // Rig.id
    rate: f32,                          // frames a second
    count: i32,                         // frames; the last is at the end
    loops: bool,
    rows: []Row,
    still: []Eight,                     // what each group holds where nothing moves
    base: [][3][8]f32,                  // places and scales: least and step
    step: [][3][8]f32,
    frames: []i16,                      // `count` of them, each `wide` long
    wide: i32,
    channels: []ChannelTrack,
    markers: []Marker,
    motion: []Trs[f32],                 // the root's way, taken out of the frames
    cuts: []i32,                        // frames never blended with the next
}
```

- **Why frames and not keys.** A pose reads two rows that lie together, in any direction and from any place,
  with no search and nothing remembered from the last time. Eight joints are decoded at once. Keys need a
  search or a cursor for each joint, a cursor is one more thing to save and to get wrong, and the times cost
  more than the values. ACL, now Unreal's default, keeps every frame for the same reasons.
- **What does not move costs nothing**: a group with nothing moving has no row. Most places and nearly all
  scales go so. A walk of one second for 64 joints is about 17 KB, against 138 KB today.
- **The rate** is chosen when the clip is built (`clip/build`), 30 unless the motion asks for more.
- **Channels** keep keys (`value/track`), since most of them are still for most of the time and some step.
- A clip belongs to a rig's names and parents. Given one of another `id`, `player` and `graph` refuse it when
  it is bound, not when it is played. `clip.on(&rig, alloc)` lays it out for another rig by names, and says
  which joints were not found. Two rigs of the same names, parents and axes share clips, whatever their
  proportions; where the bones' lengths should be the character's own, `rig/retarget` is what to use.

### `clip/build`

`Keys` holds keys as they are authored: for a joint's place, turn or scale and for a channel, at any times,
stepping, straight, cubic as glTF has them, by handles that reach in time too (Bézier's, as editors have
them), or smooth by their neighbours without overshooting (Akima's, as changed since). An editor works on
`Keys` and may sample them as they are. `keys.record(pose, time)` adds a pose, so what was played, solved,
captured or simulated becomes a clip. `keys.clip(&rig, how, alloc) -> Built ! ClipErr` makes the clip:

- The error is measured where it is seen: at points off each joint, a set distance away, in the model's space.
  So a hip's error counts through to the foot. `Built` says how large it was, where and when.
- The rate starts at 30 and goes up, to 120, while the error is over the limit (0.1 mm for a rig of a person's
  height). A joint may have a limit of its own: a finger on a trigger, a camera. A caller may set the rate
  instead.
- A stepping key on a joint becomes a change within one frame. Where the whole pose steps, a cut, it is exact.
- Refused, naming the joint and key: times that go back or are below 0, numbers that are not finite, too few
  values. `file/sanim` refuses the same, by the same function (BUG 417).

### `clip/sample`

`clip.pose(time, &pose)` and `clip.channel(i, time)`. Before the start and past the end it holds, or goes
round if the clip loops. A loop's last frame is its first, so there is no seam. Only `pose.count` joints are
worked.

### `clip/marker`

`value/marker` has the type and the walk; here they are a clip's. `Marker { name, id, at, long, value }`.
`long` is 0 for a moment. `crossed(from, to, rounds)` is a **walk**, not a list: it gives each marker passed,
in order, forward or back, over any number of loops, with the time it was passed and, for a span, whether it
began, went on or ended. Nothing is stored, so nothing can overflow.

- The start of a step is outside it and the end inside, so a marker is met once however time is cut up.
- Spans named by role say when a foot is planted. `clip/edit.find_plants` finds them.

### `clip/motion`

The root's way over the ground, or any joint's that is asked for, taken out of the frames when the clip is
built: along the ground, up, and turning, each if wanted, along the rig's `axes`, or whole. `motion(from, to,
rounds) -> Trs[f32]` gives what to move the character by. Two steps give what one long step does.

- `distance(time)` and `time_at(distance)`: how far the root has gone, and back. Playing by distance makes a
  start, stop or turn end where it should at any speed.
- `speed()`: the mean, for `pose/space`.

### `clip/edit`

Each gives a new clip and keeps markers, motion and channels right.

| | |
|---|---|
| `trim` `join` `reverse` `retime` | a part, two in a row with a blend, backwards, faster or slower |
| `close_loop` | spreads the difference between the ends over the clip |
| `mirror` `on` | the other side, another layout |
| `additive` | the difference from a pose, a frame or another clip |
| `reparent` | a helper under another joint, its motion kept |
| `through` | each frame's pose given to a function and taken back, for the same rig or another: `rig/retarget`'s map, `solve/control`'s handles, any solver |
| `plant` | feet held where they are over the marked spans |
| `make_goals` | IK bones' motion worked out from the limbs |
| `find_plants` | spans where a foot is still and low, by speed and height, with the limits said |
| `smooth` | captured motion without its tremble |
| `only` `without` | some joints |
| `keys` | back to `Keys`, thinned, for editing |

### `clip/pack`

`thin(keys, limit)`: the fewest keys that stay within an error measured in the model's space. It cuts at the
worst key, and so takes time near `n log n` where today's takes `n²` (PERFORMANCE.md 123). `compare(a, b) ->
Error` says how far two clips are apart, for whoever changes how clips are kept.

Not now: ranges for each 16 frames and 8 bits in them would halve a clip's size and cost about 1.5 times the
sampling. The layout has room for it (`Row`), and a bench decides.

## Playing

### `player`

`Cursor { clip, time, speed, wrap, paused }` is a place in a clip, a small value: `Once`, `Loop` or
`PingPong`. `cursor.step(dt)` gives the step's `from`, `to` and `rounds`, from which `clip/marker` and
`clip/motion` answer. It counts any number of loops at once, in one sum.

`Player` is a character driven from code: a rig, a cursor, an inertia, and layers over it.

```strata
hero.play(run, 0.2)                     // change to it over this long
hero.on(upper).play(reload, 0.1)        // over part of the body, and gone when done
hero.breathe = 0.5                      // an additive layer's weight
let step = hero.step(dt)
loop e in hero.events() { }             // every marker the step crossed
```

Many games need no more, and code is where their choices are already made. Nothing about a graph need be
learnt. What `play` changed is there to read: `hero.now()`, `hero.at()`, `hero.done()`.

### `player/sync`

Clips blended together keep step. A group has one leader, the clip of most weight; the others are put at the
same place between the same two marks (`LeftDown`, `RightDown`), or at the same part of the clip where there
are no marks.

- A new leader takes over at the place the old one had, so nothing jumps.
- Only the leader's events are given: one footstep, not two.
- Marks that only some of the clips have are passed over, and `setup/check` says so.

### `player/sequence`

Several clips, or parts of them, as one thing to play: `in`, `round`, `out`; a reload whose middle repeats for
each shell; a chain of blows. Parts have names and say what follows them. `go(part)` changes what comes next
at the end of this one or at a mark; `leave()` ends the part that goes round. It is what a `Slot` or a layer
plays, and a single clip is a sequence of one.

### `graph`

What a character does, as data: built once, checked, shared.

| Node | Gives |
|---|---|
| `Clip` | a clip, at its own speed or at one a number gives |
| `Scrub` | a clip at the place a number gives: a door, a bow drawn |
| `Line` `Plane` | `pose/space`, by one number or two |
| `Pick` | one of several: by a choice, by the first condition that holds, or by chance with weights, never the same twice |
| `Mix` | two or more, each by a number |
| `Over` | a layer on a base, by a mask and a number |
| `Add` | an additive layer, by a number |
| `Machine` | states |
| `Slot` | what code plays there, `matching` too, and the node below when it plays nothing |
| `Use` | another graph, with its own names for the numbers |

- **A state holds any node**, another machine among them.
- **A transition** says where from (one state, several, or any), where to, when, and over how long.
- **When** is made of: a number compared, a yes or no, a choice being one of some, `rises` (it was no and is
  yes), `finished`, `after` a part of the clip, `in` a span, and a state's own time. They join with `and`,
  `or`, `not`. Nothing else: what needs more is worked out in code and handed over as one yes or no.
- **They are looked at in the order written, and the first that holds is taken.** Those from any state come
  first. That is the whole of the priority rule.
- **Any transition may cut short another**, since a change costs and disturbs nothing (`pose/inertia`). `hold
  0.3` keeps a state for at least so long.
- `rises jump within 0.15` remembers a press that came just too soon.

**The numbers are the game's own record.**

```strata
type Drive = { speed: f32, turn: f32, grounded: bool, jump: bool, stance: Stance, aim: [2]f32 }

let person = try graph.bind[Drive](&loaded)     // each name found in the record, once
let step = run.step(&drive, dt)
```

There is no `set_float("sped", 3.0)` to get wrong. A name that is missing or of another type is an error when
the graph is bound, and while compiling where the graph is known then (with `embed`, M425). Looking the names
up with `type_info` while compiling was tried, and works. Allowed: `f32`, `bool`, `[2]f32`, `[3]f32` and
choices that carry nothing.

Refused when a graph is built, with the line: a state nothing leads to, a name not there, clips of another
rig, a state of no length that could go round for ever, a mask or number of the wrong kind.

### `graph/run`

`Run.new(alloc, &person, &rig)`.

- `step(&drive, dt) -> Step { motion, changed }`, and `events()`, a walk as in `clip/marker`, each event with
  its clip, its weight and its time in the step.
- `pose(&out)`: any thread, once `step` is done. Clips of weight 0 are never sampled.
- **A step is cut where a transition happens**, and the time left goes to the state it led to. So `after 0.8`
  holds at any frame rate and cannot be jumped over. A step makes at most as many changes as there are states,
  and says so if it stops there.
- `play(slot, what, fade)`, `play_at(slot, clip, time, fade)`, `stop(slot, fade)`, `playing(slot)`: one-off
  actions from code, or motion found by `matching`. `wants(slot)` says whether anything is heard from it now.
- `save(out)`, `load(in)`: the state `step` depends on, a few hundred bytes, for a rollback or a saved game.
  What only `pose` needs (inertia, springs) is saved apart, `save_look`, for a replay that must look the same.

### `graph/text`

```
graph person

param speed: number
param grounded: bool
param jump: bool
param aim: pair

line walk by speed smooth 0.1
    0.0 idle
    1.4 walk
    4.5 run
    sync feet

machine body
    state move = walk
    state air  = clip fall
    state land = clip land
    any  -> air  when not grounded              fade 0.10
    air  -> land when grounded                  fade 0.05
    land -> move when finished or speed > 1.0   fade 0.20

out body
    over slot action mask upper
    add  plane look by aim
```

One form, written and read by the kit: what is read and written again is the same text. An error gives line,
column and what was expected, and all of them at once. Clips are named, and found when it is bound.

### `graph/trace`

`Trace` is a ring a `Run` writes to if it is given one: each step's numbers, states, transitions with the
condition that held, weights, events. `why(state)` answers in words: "land to move at 12.433, `finished`".
`text(out)` writes it all. Without one, a step does one comparison more.

## Mending a pose: `solve`

After a pose is blended, solvers fit it to the world. Each works on `Body`:

```strata
up type Body = { rig: *Rig, pose: *Pose, model: *Model }
```

- `body.turn(j, by)` turns a joint in the model's space through the *turns*, never by taking one from a
  matrix. This cures BUG 414 in all of them.
- Every solver takes a weight, checks its joints when it is made and not each frame, allocates nothing, and
  gives how far it missed.
- A goal is a place in the model, a turn, both, or **a joint**: an IK bone, with its weight from a channel.

### `solve/order`

Each solver is called by itself, in the order the program writes. `order.make(&bound, &rig, alloc)` makes all
that a `setup` names, and `order.run(&body, inputs, dt)` runs them in one order, which the setup may change.
It has every solver in it, and is for tools, for VRM's avatars, and for games whose characters come as files:

1. `warp`: the pose to the movement.
2. `constraint` on helpers: goals to their props.
3. `control`: goals set by hand.
4. `body`, or the limbs: `foot`, then `two_bone` and `chain`.
5. `aim`: spine, neck, head, eyes.
6. `driver` and `constraint` on the body: twists, helpers of shape.
7. `spring`: what hangs from it all.
8. `ragdoll`: what physics has.

Later ones see what earlier ones did. VRM asks for the same: gaze, then constraints, then springs last.

### `solve/limit`

How far a joint may turn from rest: a *swing* of its axis, within an ellipse with four half-angles, and a
*twist* about it, from and to. A hinge is a swing of one direction. `clamp(turn) -> turn` gives the nearest
allowed one, without a jump at the edge. `soft` slows down before the edge. `setup/check.limits_from` takes
limits from what a character's own clips do, with some room. Used by `chain`, `body`, `control`, `spring` and
`ragdoll` alike: a rig's limits are said once.

### `solve/aim`

Turns joints so that an axis of the last points at a goal.

- The turn is shared out over a chain (spine 0.2, neck 0.3, head 0.5) by what each is given and its limits;
  what one cannot take, the next does.
- An up direction keeps the head level.
- **Behind.** Past what the limits reach, it lets go smoothly and takes hold again on the side the goal comes
  back on, with some difference between the two angles so it does not flicker.
- How fast it follows is a `value/spring`.

### `solve/two_bone`

An arm or a leg, exactly, by the law of cosines.

- The bend's direction, first that is given: a hint joint, a direction, the bend the pose has. A straight limb
  with no hint uses the way the rig's own limb bends at rest.
- The end joint keeps its turn in the model, or takes the goal's.
- `soften`: the last of the reach is eased, so a knee does not snap straight. `stretch`: the bones may
  lengthen by a part, 0 unless set.
- A goal out of reach, on top of the root, or at the end already are ordinary cases.

### `solve/chain`

Any number of joints: FABRIK, forward and back, on places, then turns made from places the shortest way so
that no twist creeps in. Limits are kept on each pass. It stops when it is near enough or after a set number
of turns. `along(path)` lays the chain on a curve instead: a spine, a rope, a train of trucks.

### `solve/foot`

- **When it is planted** comes from the clip's spans or a channel; failing both, from the foot's speed and
  height.
- **Planting** holds the place where the sole is still, the heel or the toe, so a foot can roll.
- **On what moves.** The place is kept in the space of what it stands on, given by the caller each frame,
  place and turn. So a turning platform carries the foot round.
- **The ground.** `foot.asks(out)` gives a ray for each foot; the caller casts them all in its own physics;
  `foot.solve(hits)` takes the answers. The foot tilts to the hit's normal within its limits.
- **The hips** come down by what the lowest foot needs and no more, smoothly.
- **Letting go** is a spring from where it was to where the clip has it. So does taking hold. Nothing jumps.
  (Today it jumps by 31 cm.)
- A plant too far from the clip's foot, or too far turned, is let go: it says when.

### `solve/gait`

Legs that step without a clip: two, four, six, eight. A foot is left where it stands until the body has gone
too far from it, and then steps to where the body will be, no more at once than the pattern allows. Its asks
and hits are `foot`'s. For spiders, robots, things put together in the game, and small corrections of a figure
that stands and turns.

### `solve/body`

A whole body reaching several goals: hands, feet, hips, head. Bodies and joints are solved by places in turn,
as Unreal's is.

- Each goal has a weight, how deep into the body it pulls, and whether its turn counts.
- Each joint has a stiffness, a limit, and a way it would rather bend.
- The hips are free, held, or first moved by the average of what the goals want, which settles soonest.
- More turns, closer. The number is the caller's, and what is left over is given back.

For one arm `two_bone` is exact and far cheaper. This is for goals that fight.

### `solve/tracked`

A body from what is known of it: the head, usually hands, sometimes hips and feet, as a headset and trackers
give them. The rest is worked out by `body` with what people do: a spine that bends before it leans, elbows
that hang, feet from `gait`. `measure(...)` fits the rig to the wearer's height and reach. A thing not seen
for a while is let go smoothly.

### `solve/constraint`

- `copy`: another joint's place, turn or scale, some axes of it, in the model's space or from rest.
- `parent`: as though under another joint; between several, by weight; or some that all follow whichever of
  them leads, a prop the hand and then the hand the prop. Changing which keeps the joint where it is.
- `twist`: a turn about the bone shared along helper joints, between one end or two, so a forearm does not
  wring.
- `lag`: follows late, by a half-life, or no faster than so much a second.
- `within`: a place kept in a box or a distance of another; `floor`: not below a plane, sticking to it if
  asked.
- `stretch`: reaches a place by growing along the bone, its volume kept. `pivot`: turns about a place that may
  change, as a foot rolls from heel to toe.
- `on_path`: a place and turn along a curve.
- `between`: a place and turn between two joints.
- They run in the order that needs nothing worked out twice. A loop among them is refused when they are made.

### `solve/spring`

Joints that swing: hair, ears, tails, straps, coats.

- Each chain has a stiffness, drag, gravity and a radius, the names and meanings of VRM's, so a VRM model's
  work as they are; wind besides; and a `solve/limit` for how far.
- Colliders on joints: spheres, capsules, planes.
- **Steps of its own**, 60 a second unless set, with what is left over blended, so the look does not change
  with the frame rate. At most four a frame.
- `center`: the space it swings in, so a hat does not fly off in a train.
- `reset()` for a teleport, and by itself when the root moves further than a set length in one step.

### `solve/warp`

- `stride`: legs reach further or less to the speed given, through the feet's goals, up to where it looks
  stretched.
- `direction`: hips turn to the way of moving and the spine back again, so one forward walk serves diagonals.
- `slope`: the feet's plane to the ground's.
- `lean`: into a turn or a start.
- `reach`: over a span of a clip, the root motion is bent to end at a place and turn: a ledge, a chair, a
  partner. It changes `step`'s motion, so it is asked in `step`, and gives the same result at any frame rate.

### `solve/control`

Handles, for a tool, a cutscene or code: a handle a limb by joints (*forward*) or by its end (*reach*), one
slider between the two; a space each handle keeps to; a handle for the hips, spine, look.

- `apply` moves the rig by the handles. `read` works out the handles from a pose. `read` then `apply` gives
  the pose back. So any clip can be turned into handles, changed, and made a clip again (`clip/edit.through`).
- Changing a limb between the two ways, or a handle between spaces, leaves the pose as it was.

### `solve/driver`

A joint's pose moves others or sets channels.

- `Curve`: one angle of one joint to one number.
- `Clip`: one angle to a place in a clip: a fist, a wing folding, a lever.
- `Poses`: some known poses of a joint, each with what it wants; between them by how near each is (radial
  basis functions over the turn). Helper joints that keep a shoulder's shape, a morph that mends an elbow.
- What a known pose gives, it gives exactly. The sums are done when it is made; a frame costs a few products
  each.

### `solve/ragdoll`

The kit never steps physics. It says what bodies a character has and turns poses into targets and back.

- `Setup` gives each body its joint, shape (capsule, box), mass and limit, worked out from the skin by
  `setup`.
- `targets(pose)` gives places, turns and speeds for the bodies; `take(bodies)` lays theirs over the pose, by
  a weight for each joint.
- Three ways, for each part of the body, and changes between them that do not jump: follow the clip, follow it
  by force and give way when hit, hang limp.
- **Getting up**: `lies()` gives the pose, and the caller asks `matching`, or goes by whether it is on its
  back, for the clip that starts nearest.
- It imports no physics: places, turns, speeds and limits are plain numbers, and any physics will do.
  `kit.physics` can be one when it has joints with limits and motors, which it has not now.

## Making a rig: `setup`

`setup` is for the workshop: it may take seconds and memory. A game that ships what it made needs only `setup`
itself, to read the text.

### `setup`

Everything decided for one character, in one text: roles, mirror pairs, masks by name, limits, goals and
hints, planting, springs and colliders, drivers, controls, bodies, levels of detail. By joints' names, so that
it lasts when the mesh is exported again.

`parse(text) -> Setup ! `, `bind(&setup, &rig) -> Bound ! ` (every name found or listed), `text(out)`.
`Setup.guess(&rig)` writes a first one from the roles, to be mended. `bound.read[foot.Settings]("foot",
"left")` gives a solver its numbers: the text has a section for each, and a program may add its own.

### `setup/template`

`biped`, `quadruped`, `bird`, `hand`, `tail`, `wing`, `spider`, and `join` to put parts together: how many
spine joints, fingers, twists, and whether there are goals and hints. A template is a `Rig` with roles and a
`Setup`. `with_goals(&rig)` adds IK bones to a rig that has none.

### `setup/fit`

A template placed in a mesh.

- `Points`: some places the user gives, on one side or both: chin, wrists, elbows, knees, ankles, groin. The
  rest follows by the template's proportions, moved to the middle of the mesh there.
- `guess(mesh) -> Points` for a body standing with its arms away from it: the ends of the shape are head,
  hands and feet. It says how sure it is of each, and never replaces a point that was given.

### `setup/orient`

Each joint's own axes set by one rule: one axis along the bone, one the way it bends, left the mirror of
right. The rest pose does not move, skins keep their place, and clips are turned to match. Rigs so made can
share clips' raw turns.

### `setup/weights`

**Distance through the inside of the mesh** (*geodesic voxel binding*).

1. The mesh is cut into small cells: outside, skin, inside.
2. From each bone's cells, distance is walked through the inside, so a hand near a thigh is far from it.
3. A vertex leans on the nearest bones, more the nearer, by a falloff.
4. `skin.keep`: at most so many each, adding up to 1.

It takes meshes with holes, loose parts and faces that cross, as real ones have. The weak spot is a gap
narrower than a cell, which joins what it should not: the cell's size is a setting, `check` shows where cells
joined two parts, and a seam can be drawn by hand. Bones outside the mesh are listed, with the nearest way in.

### `setup/paint`

On weights that are there: `smooth` along the surface, `mirror`, `limit`, `normalise`, `move` from one joint
to another, `rigid` for a part, `lock` a joint, and `copy` from one mesh to another by the nearest place on
it, for clothes over a body. The brush is an editor's; what it does is here.

### `setup/check`

`check(&rig, skins, clips, &setup) -> []Fault`, each with a kind, joint or vertex, how much, and what to do.

| | |
|---|---|
| Rig | standing or facing another way than its `axes` say, or of an unlikely height; scale on a joint with children; axes that disagree left and right; a joint outside its mesh; a bone of no length; names twice |
| Skin | vertices tied to nothing, to a helper, to the wrong side; weights that jump along an edge |
| Clips | a loop that does not close; feet that slide while planted; marks that others in the group lack; turns too fast |
| Goals | an IK bone that has drifted from its limb; a hint on the wrong side; a goal out of reach |
| Setup | a section or name nobody reads; limits the clips break; springs through a collider at rest; two solvers that own one joint |

## Motion matching

### `matching`

In place of states: every few frames, look through all the motion there is for the frame that best continues
this pose towards where the character is heading, and change to it.

- The query is made from the numbers kept for the frame being played and from the trajectory, never from a
  posed body, so it is part of `step` and a hidden character chooses as a seen one does.
- `Search.find(query) -> Found { clip, time, cost, parts }`. `parts` says what each part of the query cost:
  the first thing one asks when it picks badly.
- **It looks through everything, in rows eight numbers wide**, with boxes around runs of 16 and 64 frames that
  let most be passed over. No tree: with some 25 numbers a frame a tree saves little, and rows are read in
  order.
- Staying where it is costs a little less, so it does not flutter. The frames near the end of a clip, and
  those just played, are left out. Marks on clips choose what may be found: only `crouch`, never `hurt`.
- How often is the caller's: ten times a second by default, and at once when the wish changes.
- The change itself is `pose/inertia`.
- It plays by itself, or into a `graph`'s slot, so a character may use it to walk and states for the rest.
  `run.wants(slot)` says when to look.
- **Choosing by pose alone**, with no trajectory, is the same search: the best place to come in to a run, the
  clip to get up with.

### `matching/database`

The numbers for each frame: feet's places and speeds, the hips' speed, and the root's way at some times ahead.
Which, and how much each counts, is a list; the defaults are those of the papers. Each number is brought to
one spread, so that weights mean the same. `build(clips, features, alloc)`, saved in `.sanim`. The type and
the search are `matching`'s, so a game that ships a library has none of the building. Clips are mirrored on
building if asked, which doubles the motion for nothing.

## The face

### `face`

An `Expression` is a name and some channels' weights: `smile`, `blink_left`. `Face` has a rig's, and `apply`
adds them up on the pose's channels, each held within 0 to 1.

- Names known: ARKit's 52, VRM's, and the 15 mouth shapes of Oculus. `map(from, to)` turns one set's weights
  into another's, for a camera's capture on a model made for a different set.
- An expression may hold back the blink, the gaze or the mouth, as VRM has it: closed eyes do not blink again.
- Joints too, for a jaw that is a bone.

### `face/viseme`

`Cues`, mouth shapes and times, read from Rhubarb's TSV or built. `at(time)` gives weights that run into each
other as mouths do, by a time before and after. Played with a sound, it goes by the sound's own time, given by
the caller.

Finding the shapes in sound is not here: it is the recognizing of speech.

### `face/gaze`

Eyes by joints or channels, within their limits, each to the goal, so near things are looked at with both.
What eyes cannot reach is left to the head (`solve/aim`). Small quick movements and blinks at uneven times,
from a seed; a blink with a large turn.

## Skins

### `skin`

- `Vertex { place, normal, tangent, joints: [4]u16, weights: [4]f32 }`, and up to eight by a second row, as
  glTF has them.
- `palette` takes a size for each joint that its children do not take: thicker arms, a larger head, from a
  slider.
- `keep(ids, weights, most)`: the heaviest, adding up to 1, what was dropped said.
- `check(vertices, &rig)` once, on loading. **`deform` checks nothing**: today it checks every vertex every
  time.
- `deform(vertices, palette, out)`: places, normals and tangents, `f32`, a vertex in some 17 ns or less.
  Normals by the matrix, put right for uneven scale only where a joint has it.
- **Bounds without vertices**: a box about what each joint moves, found on loading. In a frame, the boxes of
  the joints joined: never smaller than the mesh, for the cost of the joints.
- For the graphics card: the palette, the last frame's for motion blur, and the layout in one comment.

`load[M: Meshes](from: *M, mesh, alloc)` fills the vertices from any reader of files, for whoever skins here
and not on the graphics card, or wants bounds. It asks what [`file/source`](#filesource) does not, and is a
shortcut as that is:

```strata
up type Meshes = interface {
    fn meshes(self) -> i64
    // Its node, its skin (-1 for none), how many fours of joints a vertex has, how many shapes.
    fn mesh(self, mesh: i64) -> (i64, i64, i64, i64)
    // Places, normals, tangents with their side; the last two may be empty.
    fn mesh_points(self, mesh: i64) -> ([][3]f32, [][3]f32, [][4]f32)
    // One four of each vertex: which of the skin's joints, and their weights.
    fn mesh_ties(self, mesh: i64, four: i64) -> ([][4]u16, [][4]f32)
    // How far a shape moves each place, normal and tangent; the last two may be empty.
    fn mesh_shape(self, mesh: i64, shape: i64) -> ([][3]f32, [][3]f32, [][3]f32)
}
```

### `skin/morph`

Shapes as the vertices that move and how far, in runs. Weights come from channels. Shapes at 0 are not
touched. `morph.load` asks `skin`'s `Meshes` for them. Before skinning, as glTF has it.

### `skin/dual`

Dual quaternions: a twisted forearm keeps its thickness. Even scale only; uneven is done first by matrices. A
weight for each vertex between this and `skin`. The palette for the graphics card besides.

### `skin/bake`

A clip's palettes as a texture, a row a frame, for crowds drawn without any pose worked out; or the vertices
themselves, for small meshes and for cloth from elsewhere. It gives the pixels, the size, and how to read
them. Changes between two clips blend two rows.

### `skin/cutout`

Flat characters are rigs too: joints in a plane, clips, blends, IK, springs and markers are all as above. Here
is what they have besides: pieces on joints, each with several pictures; which picture is seen and which piece
is in front, both of which clips change in steps by channels; whole sets of pictures, for clothes and other
figures on one rig. Pieces that bend are meshes with `skin` and `skin/morph`. It gives pieces in order, with
their matrices. Pictures are the caller's.

## Values

For anything that is not a skeleton: a menu, a camera, a light, a colour, a sprite. None of these imports
anything else of the kit but each other. They take any number, array of numbers, or `Quat`.

- **`track`** `Track[T]`: keys at times, stepping, straight or cubic, with a mode for before and after.
  `at(time)`; a cursor for a walk forward. Angles go the short way round if asked. Its keys go from one to the
  next in the ways `Keys` know.
- **`tween`** `Tween[T]`: from, to, over how long, by which curve (`kit.math.ease`), after a wait, repeated or
  there and back. `step(dt) -> T`, `done`. Started again on the way, it goes on from where it is. `was(place)`
  starts from where a thing just was, for one that has been moved in its list.
- **`spring`** `Spring[T]`: follows a target by a half-life, with or without a bounce, its speed kept, so a
  target may change at any time. Worked out exactly, so any frame rate gives the same path. `damp(x, to,
  half_life, dt)` for the plain case, the one that is most often written wrong. `Throw` for a flick that slows
  to a stop, at a mark or a step if there are some.
- **`wiggle`** `Wiggle[T]`: smooth chance about 0, by a seed, a speed and a size, with a time to die away: a
  shake, breath, a hand that is not quite still. The same at any frame rate.
- **`marker`** names at moments and over spans, and the walk that finds those passed (`clip/marker`).
- **`trajectory`** where a thing has been, a ring of places, and where it will be: from a stick, by a spring;
  or along a path, given as a list of points, whoever found it. `matching` and `solve/warp` read it.
- **`path`** along a `kit.math.curve.spline`: at an even speed, by distance, turning with it or not.
- **`timeline`** things in order: spans with a name and a number, which the caller takes for tweens, clips,
  tracks or sounds, markers, and other timelines, placed by time, after one another, or by a name. `stagger(n,
  by)`, from the first, the middle, the ends or by chance. Spans may be added and moved while it plays.
  `step(dt)` says what is running, how far in, and what began and ended; it may be put anywhere, played
  backwards, or stopped. It holds no functions: the caller does what it says. So a cutscene can be saved, and
  its end is reached properly when it is skipped.
- **`flipbook`** frames of a sheet with their own lengths, once, round, or there and back, with markers.

## Many at once: `crowd`

- `step(runs[lo..hi], drives[lo..hi], dt)` and `pose(runs[lo..hi], out[lo..hi])` take a part of the characters
  and touch nothing outside it. **The caller gives the parts to its own threads**, `kit.jobs`' or any, or does
  all in one. How it is divided never changes a result, for characters share only what is never changed.
- A run is a `graph/run`, a `Player` or anyone's type with `step` and `pose`.
- What looks at all of them, `plan` and `share`, is quick and is called once, between the two.
- **Not all every frame.** Each character has an importance, which the caller gives (its size on the screen,
  say). `plan(budget)` says who is posed this frame and to what level of detail; between, poses are blended
  from the last two. `step` is never left out, so the game's rules do not depend on the view.
- Time is not read, so the plan is by counted joints: the same on every machine. A caller may set the budget
  from what it timed.
- **Shared poses**: characters in one state at one time have one pose. `share` groups them, with times brought
  to a set number of steps.

## To be seen: `draw`

Lines with colours, in memory the caller gives: bones, axes, names' places, sockets, limits as cones, goals
and by how much they were missed, planted feet, springs and colliders, the matching's path. No renderer is
known to it, and no solver: it takes what they give as numbers.

## Files

### `file/source`

```strata
let file = try gltf.open(path, alloc)               // kit.model's, or any other's
let got = try source.load(&file, alloc)             // rigs, clips, tracks
```

`load[S: Source](from: *S, alloc) -> Loaded ! SourceErr`, or `load_into(from, axes, alloc)` for another
convention: `Loaded { rigs, clips, tracks, unread }`.

- **It is a shortcut and not the only way in.** `load` does nothing but fill `rig.Builder` and `Keys` from
  what the file says. A small format of one's own fills them itself: a joint a call, a track a call.
- **`Source` is what a reader must be able to say**, nine questions, every answer a number, a `str`, a slice
  or a tuple of them:

```strata
up type Source = interface {
    // Right, up, ahead, each along one axis, and how much a metre is.
    fn axes(self) -> ([3]f32, [3]f32, [3]f32, f64)

    fn nodes(self) -> i64
    // Its name, its parent (-1 for none), and at rest its place, turn (x, y, z, w) and scale.
    fn node(self, node: i64) -> (str, i64, [3]f32, [4]f32, [3]f32)
    // The names of its mesh's shapes, and how much of each at rest.
    fn node_shapes(self, node: i64) -> ([]str, []f32)

    fn skins(self) -> i64
    // Its name, its joints as nodes, and from the mesh to each joint at rest, by columns.
    fn skin(self, skin: i64) -> (str, []i32, [][4][4]f32)

    fn animations(self) -> i64
    // Its name, and how many tracks it has.
    fn animation(self, animation: i64) -> (str, i64)
    // The node (-1 for none); what moves: "translation", "rotation", "scale", "weights" or any
    // other name; "step", "linear" or "cubic"; the times in seconds; and the values one after
    // another, for "cubic" the slope in, the value and the slope out of each key.
    fn track(self, animation: i64, track: i64) -> (i64, str, str, []f32, []f32)
}
```

- **Meshes are asked for by [`skin`](#skin)**, through an interface of its own, so a program that skins on the
  graphics card has none of that.
- Tried with two readers that know nothing of each other or of the kit: a figure with a skin and shapes, and a
  door in centimetres with z up and neither. The answers are checked as they come, and a wrong one is refused
  by its number: a parent that is not there, a skin with more joints than matrices, a way of going between
  keys that is none of the three, values that do not fit the times.
- What is asked stays the reader's: names and numbers are copied, and the file may be closed after `load`.
  `kit.model.gltf` is to have a document with these methods (`open`; today it has none, and each function
  reads the bytes again). It does not import this kit, and this kit does not import it. A reader of FBX or USD
  fits by having them too.
- The compiler writes the calls straight in, since the type is known: nothing is looked up. A type that does
  not fit is refused with the method it lacks.
- **The reader opens files, the kit knows skeletons.** Whole-number formats and scattered values are the
  reader's to widen. Here: the three kinds of keys, morph weights, several skins, joints whose skeleton is not
  the root, nodes above the joints with a scale (`Armature` at 0.01), which are put into the root so that no
  solver meets them. (Strata3D wrote 385 lines for this step.)
- Tracks of other things (`KHR_animation_pointer`) become `value/track`s by the property's name.
- `setup.Avatar`, for what VRM adds: roles, springs, constraints, expressions, gaze, each as a section of
  names and numbers. `setup.from_avatar` makes a `Setup` of it.
- What was not understood is listed in `unread`, never dropped in silence.
- Animations without a skin, a door or a crane, are a rig of their nodes.
- Today `kit.model.gltf` imports `kit.anim.clip` to pose a model. That goes: a program that wants a posed
  model loads it here and asks `skin`.

### `file/bvh`

Motion capture, read and written: any order of channels, any rate. A rig and a clip, for `rig/retarget`.

### `file/sanim`

The kit's own box: a header, a list of parts, each with its kind, name, version and check, and any number of
rigs, clips, graphs, setups and libraries for `matching`, each written and read by its own module, aligned so
that a clip's frames are used where they lie in a mapped file. All of it is checked before any is used, by the
same functions that builders use. An old version is read or refused by name, never guessed. Whoever wants it
smaller packs the bytes, with `kit.compress` or as their files are packed anyway.

## What becomes of today's kit

| Today | Goes to |
|---|---|
| `math` | `kit.math.quat`, `trs`; matrices, `PI`, `is_finite`, `lerp` are `std.math`'s |
| `rig` | `rig`, `pose`; `eval_index` and authored numbers go, `clip` lays itself out for the rig |
| `clip` | `clip/build` (`Keys`), `clip`, `clip/sample`; `Cursor` for keys goes |
| `player` | `player`; `PlayerSnapshot` goes, a `Cursor` is copied |
| `blend` | `rig/mask`, `pose/mix`, `pose/space`, `player/sync`, `graph`, `graph/run`; `EaseKind` to `kit.math.ease` |
| `root_motion` | `clip/motion` |
| `ik` | `solve/aim`, `two_bone`, `chain`, `foot`, `rig/retarget` |
| `skin` | `skin`, `skin/morph`; `Aabb` is `kit.math.shape`'s box |
| `bake` | `file/sanim`, `clip/pack` |
| `interchange` | `file/source`; its made-up file goes to the tests |
| `ui.anim` | `value/tween`; its curves to `kit.math.ease` |

`destroy` is `free` everywhere. Results come back as values, not through pointers. The README is written anew:
today's has the matrices' storage wrong and speaks of stages of building. Strata3D, Strata3D2, `anim_lab`,
`anim_tool`, `anim_panel`, `anim_bench` and `anim_consumer` use the kit and are brought along.

| Logged | Cured by |
|---|---|
| BUG 414, scaled parents | `Model.turn`, `Body.turn` |
| BUG 415, retargeting | changes from rest in the model's space |
| BUG 416, a jump at the edge | the nearest point of the edge |
| BUG 417, bad files taken | one check for builder and file; `thin` gives an error |
| PERFORMANCE 123, thinning | cut at the worst key |
| PERFORMANCE 124, eight at once | the compiler, first |

## The order of the work

It is in [ROADMAP.md](ROADMAP.md), beside this file: sixteen milestones, the first waiting on `kit.math`'s
first, each ending with something that can be used, tested and timed. The second is not done until the
compiler keeps eight floats in a register. Today's modules go when what replaces them is done, and after the
ninth nothing of the old kit is left.

## How it is tested and timed

**Properties**, over many made-up rigs, poses and clips:

- a pose to the model and back is the same; mirrored twice, the same; packed and unpacked, within the step
- weight 0 changes no bit; blending with itself changes nothing; weights add up to 1
- one long step and many short ones give the same root motion, the same events once each, the same state
- a run saved, stepped, put back and stepped again gives the same bits; so does any number of workers
- one joint and eight side by side give the same bits
- a rig, clip and skin taken to another convention and posed are the pose taken there; and back, the same
- a goal in reach is met, under any parent: scaled, turned, moved, with a scale of 0.01 above it
- nothing jumps: along any line through a blend space, across a change cut short, when a foot is let go, when
  a goal goes behind
- no function gives a NaN from finite numbers; every joint's turn stays one long
- a file cut short, or with any byte changed, is refused and never read past its end

**Known answers**: a rig, clip and poses worked out by another program (Khronos' sample models), and each
logged bug's own case.

**Benches**, with `bench` when it is there (M423). A part is done when it is within 1.3 times what is written
by hand:

| | Today | Mark |
|---|---|---|
| Sample 64 joints | 6,900 ns | 115 ns |
| Blend two poses | 7,300 ns | 100 ns |
| Local pose to model, with turns | 4,100 ns (matrices alone) | 480 ns |
| A character: step, three clips blended, posed | | 1,500 ns, a guess |
| Skin a vertex | 108 ns | 12 ns, a guess |
| Thin a track of 3,600 keys | 1,061 ms | 5 ms, a guess |

The guesses are put right by the first measurement; the other marks come from the trials above. Besides these:
a clip's bytes a joint a frame, a build's time and size for a program that uses only `value/tween`, and 1,000
characters on all workers.

**To be measured while building, since the answer decides something**: 8-bit ranges in clips; dead blending
beside carrying the offset, by the greatest jump in speed and in its change; how many turns `chain` and `body`
need; cells' size in `setup/weights`; boxes of 16 and 64 frames in `matching`.

## Chosen, refused, left out

**The user's**, 2026-12-22: one kit; values of any kind belong in it; so does setting up a rig; IK bones are
part of rigs; all of this kept in the kit's folder until it is done.

**Settled by survey, by measuring and by the rule** (one way to do a thing, small, quick, clear to read):

| | Instead of | Because |
|---|---|---|
| Frames evenly spaced | keys with cursors | two rows to read, any direction, nothing remembered; ACL and Unreal do so |
| Eight joints side by side | a record a joint | nine times quicker once compiled well, no slower now |
| 16 bits, four numbers a turn | three | 0.003° against 0.7° without `w`; the largest left out cannot be done eight at once |
| nlerp | slerp | 0.03° apart between frames |
| Matrices in the model | place, turn, scale | shear is kept exactly |
| Dead blending | crossfade, offset carried | one clip to play, any change can be cut short, one blend function |
| Triangles in a plane | gradient bands | three clips at most, where bands may want them all |
| Boundaries: interfaces, slices, parts | importing `kit.model` and `kit.jobs` | the user's: an animation kit should not tie one to a reader or a scheduler, and an engine, which should, is a megakit. ozz-animation, ACL and Box2D are cut the same way. Tried: one call still loads, and characters in parts give the same bits |
| A record for a graph's numbers | names in text at run time | mistakes found when bound or compiled; names in text are a known complaint of Unity's |
| Transitions in the order written | priorities, sources of interruption | one rule, seen on the page |
| Playing from code first | a graph for everything | Animancer, sold for Unity, exists for just this |
| Events as a walk | a list of a fixed length | none lost |
| The ground asked in one go | a function called back | any physics, any thread |
| FABRIK in `chain`, places in `body` | one solver | a tail is cheap; goals that fight are not |
| Cells for weights | heat, biharmonic | meshes with holes; heat gave good weights for 9 of 20 meshes in one test |
| Looking through all of `matching` | a tree | too many numbers a frame for a tree |

**Left out**: motion made by a neural network, and learned matching, which need one; recognizing speech; FBX,
Spine and other closed formats; editors with windows, whose operations are all here; cloth and soft bodies,
which are physics'; shaders; receiving live capture over a network, whose poses go in by `pose` and
`rig/retarget` like any others.

**Needs others**: `embed` (M425) for graphs checked while compiling; `bench`
(M423), without which timing is done as `anim_bench` does it.

## How complete it is

Gone through on 2026-12-22 by the lists other libraries give of themselves.

| Whose list | What it has that is here | Added by going through it | Left out |
|---|---|---|---|
| [ozz-animation](https://guillaumeblanc.github.io/ozz-animation/documentation/features/), 26 features | 22; retargeting and dual quaternions, which it only plans, among them | limits by joint; motion taken from any joint | reading FBX, which is a reader's; gradient bands |
| Unreal: [16 skeletal controls](https://dev.epicgames.com/documentation/en-us/unreal-engine/animation-blueprint-skeletal-controls-in-unreal-engine), [blend nodes](https://dev.epicgames.com/documentation/en-us/unreal-engine/animation-blueprint-blend-nodes-in-unreal-engine), [the system's parts](https://dev.epicgames.com/documentation/en-us/unreal-engine/skeletal-mesh-animation-system-in-unreal-engine) | aim, two bones, chains, along a curve, springs, twist, drivers, slots, sync, blend spaces, matching, mirror, retarget, baked vertices | sequences (its montages and composites); picking by conditions (its chooser) or by chance | a small physics inside the graph; learned deforming; live capture's protocols |
| [Unity's rigging](https://docs.unity3d.com/Packages/com.unity.animation.rigging@1.3/manual/ConstraintComponents.html), 12 constraints | nine | `lag`, `twist` between two ends, some that follow whichever leads | |
| Godot: [skeleton modifiers](https://docs.godotengine.org/en/stable/classes/class_skeletonmodifier3d.html), [tracks](https://docs.godotengine.org/en/stable/classes/class_animation.html), nodes of its tree | all of the tree's; its look, IK, spring, twist, retarget | a limit on speed; smooth keys and Bézier's; angles the short way; bodies from headsets; a skin's size by joint | calling methods from a track |
| [Blender's constraints](https://docs.blender.org/manual/en/latest/animation/constraints/index.html), 29 | copies, limits, tracking, IK, along a curve, parents | `within`, `floor`, `stretch`, `pivot`, `on_path`, an angle that moves a clip | shrinking onto a surface: the caller casts, as for feet; following a camera's film; motion or places read from other files and meshes |
| [Final IK](https://www.root-motion.com/finalikdox/html/pages.html), 16 pages | aim, limbs, chains, full body, ground, look, limits, baking | `solve/tracked`, `solve/gait`, `keys.record` | a system for using things in the world: `warp.reach`, a hand's pose by `pose/mix.over` and a socket do it |
| [Spine](http://esotericsoftware.com/spine-json-format), its file's parts | bones, IK, paths, deforming, events, skins | `skin/cutout` | its file |
| [GSAP](https://gsap.com/docs/v3/) and [Motion](https://motion.dev/docs/gsap-vs-motion) | tweens, eases, staggers, timelines, springs, paths, flicks | `wiggle`; throws to a mark; staggers from the middle; timelines changed while they play; `was` | what is a page's: text split up, drawing and changing outlines, scrolling and dragging, which only give a number here |
| [bevy_animation](https://docs.rs/bevy_animation/latest/bevy_animation/all.html), all its items; [three.js](https://threejs.org/docs/), its names for animation | all: graphs, masks, transitions, events; tracks of any type, morphs, a chain solver | Bézier's keys, as Godot's | |

What was read is each list, not every page behind it. Of
[Animancer](https://kybernetik.com.au/animancer/docs/manual/) it was the manual's contents, and nothing in
them is missing here but its tools for Unity.

## Sources

Standing alone: [ozz's raw
structures](https://guillaumeblanc.github.io/ozz-animation/documentation/animation_offline) and [its tools
apart](https://guillaumeblanc.github.io/ozz-animation/documentation/toolset),
[ACL](https://raw.githubusercontent.com/nfrechette/acl/develop/README.md), [Box2D's
threads](https://box2d.org/documentation/group__world.html).

Layout and sampling: [ozz's
runtime](https://guillaumeblanc.github.io/ozz-animation/documentation/animation_runtime), [its
features](https://guillaumeblanc.github.io/ozz-animation/documentation/features), [ACL in Unreal
5.3](https://nfrechette.github.io/2023/09/17/acl_in_ue), [ACL's
decompression](https://nfrechette.github.io/2018/05/11/acl_decompression_baseline), [error through a
chain](https://nfrechette.github.io/2023/02/26/dominance_based_error_estimation). Turns: [slerp and its
speed](https://splines.readthedocs.io/en/latest/rotation/slerp.html), [linear blending of close
turns](https://cs.uky.edu/~cheng/cs633/quaternion.html). Scale: [uneven scale in a
skeleton](https://gamedev.net/forums/topic/484984-skeletal-animation-non-uniform-scale/), [Disney's dual
quaternions](https://media.disneyanimation.com/uploads/production/publication_asset/98/asset/dualQ.pdf).

Playing: [dead blending](https://theorangeduck.com/page/dead-blending), [Unreal's blend
nodes](https://dev.epicgames.com/documentation/en-us/unreal-engine/animation-blueprint-blend-nodes-in-unreal-engine),
[sync
groups](https://dev.epicgames.com/documentation/en-us/unreal-engine/animation-sync-groups-in-unreal-engine),
[threads and
cost](https://dev.epicgames.com/documentation/en-us/unreal-engine/animation-optimization-in-unreal-engine),
[Unity's interruptions](https://unity.com/blog/engine-platform/state-machine-transition-interruptions), [why
Animancer](https://kybernetik.com.au/animancer/docs/introduction/mecanim-vs-animancer/why), [Bevy's
graph](https://docs.rs/bevy/0.17.2/bevy/animation/graph/index.html), [RealityKit's shared
graphs](https://developer.apple.com/documentation/realitykit/animationgraphcomponent.md), [the Rewind
Debugger](https://dev.epicgames.com/documentation/en-us/unreal-engine/animation-rewind-debugger-in-unreal-engine),
[Godot's tree](https://docs.godotengine.org/en/4.8/tutorials/animation/animation_tree.html).

Solvers: [full-body
IK](https://dev.epicgames.com/documentation/en-us/unreal-engine/control-rig-full-body-ik-in-unreal-engine),
[FABRIK](https://docs.vulkan.org/tutorial/latest/Advanced_glTF/Procedural_Animation_IK/03_fabrik.html), [swing
and twist](https://docs.vulkan.org/tutorial/latest/Advanced_glTF/Procedural_Animation_IK/02_ccd_ik.html),
[Unity's
constraints](https://docs.unity3d.com/Packages/com.unity.animation.rigging@1.2/manual/ConstraintComponents.html),
[Godot's modifiers](https://docs.godotengine.org/en/latest/classes/class_skeletonmodifier3d.html), [springs by
half-life](https://theorangeduck.com/page/spring-roll-call), [pose
warping](https://dev.epicgames.com/documentation/en-us/unreal-engine/pose-warping-in-unreal-engine), [motion
warping](https://dev.epicgames.com/documentation/en-us/unreal-engine/motion-warping-in-unreal-engine), [feet
that slide](https://arxiv.org/pdf/2208.04598), [VRM](https://vrm.dev/vrm1/), [spring bones'
numbers](https://docs.godotengine.org/en/4.5/classes/class_springbonesimulator3d.html).

Rigs: [Unreal's
retargeting](https://dev.epicgames.com/documentation/en-us/unreal-engine/ik-rig-animation-retargeting-in-unreal-engine),
[voxel binding](https://diglib.eg.org/items/3d3458d9-bdf2-41c7-8b84-5da16b5cd637/full),
[Maya's](https://help.autodesk.com/cloudhelp/2017/ENU/Maya/files/GUID-5EFDB81B-E332-4D6C-B1BB-0B989AD2F2C7.htm),
[heat on 20 meshes](https://arxiv.org/pdf/2608.11272),
[Rigify](https://docs.blender.org/manual/en/4.3/addons/rigging/rigify/rig_features.html), [Control Rig, both
ways](https://dev.epicgames.com/documentation/en-us/unreal-engine/control-rig-forwards-solve-and-backwards-solve-in-unreal-engine),
[poses that drive](https://dev.epicgames.com/documentation/metahuman/authoring-rbf-in-maya?lang=en-US).

The rest: [learned motion
matching](https://www.theorangeduck.com/media/uploads/other_stuff/Learned_Motion_Matching.pdf), [O3DE's motion
matching](https://docs.o3de.org/blog/posts/blog-motionmatching/),
[Rhubarb](https://github.com/meshonline/rhubarb-lip-sync), [Oculus' mouth
shapes](https://developers.meta.com/vr/documentation/unity/audio-ovrlipsync-viseme-reference/), [ARKit's
shapes](https://developer.apple.com/documentation/arkit/arfaceanchor/blendshapelocation.md), [Unreal's
budgets](https://dev.epicgames.com/documentation/en-us/unreal-engine/animation-budget-allocator-in-unreal-engine),
[lag compensation](https://developer.valvesoftware.com/wiki/Lag_Compensation), [dual
quaternions](https://users.cs.utah.edu/~ladislav/dq/index.html),
[BVH](https://research.cs.wisc.edu/graphics/Courses/cs-838-1999/Jeff/BVH.html), [glTF
2.0](https://registry.khronos.org/glTF/specs/2.0/glTF-2.0.html), [Motion's list beside
GSAP's](https://motion.dev/docs/feature-comparison).

Pages were read as search extracts for the most part, not whole. From general knowledge, and to be checked
when built: gradient bands, the soft reach of a two-bone limb, textures of joints for crowds, ragdolls'
motors, the names each tool gives its bones, and the bounds of 16 and 64 frames in `matching`.
