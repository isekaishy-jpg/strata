# `kit.anim`: animation

Reference for Strata `v1.10.0`: what the kit holds and what it expects of its caller. For signatures, settings and edge cases, read the modules in [this folder](.), or run `strata doc` on one (`strata doc kit/anim/clip.str`). Each opens with what it is for and how it is used.

Rigs, clips, playing and blending, graphs, solvers, skinning, one rig's motion on another, setting up a mesh that has no rig; and animation without a skeleton: tweens, curves, flipbooks, cutouts. All on the processor, with no window, no graphics card and no file access.

```strata
use kit.anim.file.source
use kit.anim.player
use kit.anim.pose
use kit.model.gltf
use std.mem

up fn frames(bytes: []u8, dt: f64, alloc: mem.Allocator) -> void ! source.SourceErr {
    var file = gltf.open(bytes, null, alloc) catch { return ok() }
    defer file.close()
    var model = try source.load(&file, source.Want {}, alloc)
    defer model.free()
    let (r, walk) = (&model.rigs[0], model.clip("walk"))
    if walk == null { return ok() }

    var hero = player.Player.new(alloc, r)
    defer hero.free()
    var (p, m) = (pose.Pose.new(alloc, r), pose.Model.new(alloc, r))
    hero.play(walk, 0.2)            // over a fifth of a second

    loop _ in 0..60 {
        let went = hero.step(dt)    // where to move the character by
        hero.pose(&p)               // how every joint is in its parent
        p.to_model(r, &m)           // and in the model, for `Model.palette` and the graphics card
    }
    return ok()
}
```

[`examples/anim_consumer.str`](../../examples/anim_consumer.str) is a small program from end to end, and [`examples/anim_lab.str`](../../examples/anim_lab.str) a window with a person made of code who walks, runs, jumps and waves. [`examples/anim_tool.str`](../../examples/anim_tool.str) looks into clips and turns BVH files into them.

1. [What it promises](#what-it-promises)
2. [Which one to use](#which-one-to-use)
3. [A frame](#a-frame)
4. [What the program answers](#what-the-program-answers)
5. [Conventions](#conventions)
6. [Modules](#modules): [the core](#the-core), [playing](#playing), [solvers](#solvers), [making a rig](#making-a-rig), [faces, skins, many](#faces-skins-many), [values](#values), [files](#files)
7. [What it costs](#what-it-costs)
8. [What is not here](#what-is-not-here)
9. [Working on the kit](#working-on-the-kit)

## What it promises

- **What is shared never changes.** A `Rig`, `Clip`, `Graph` or `Setup` is built once and then only read, by any number of characters on any threads. A character has its own `Player` or `Run`.
- **Stepping and posing are two calls.** `step` moves time, chooses states, finds events and the way gone: little work, and what a game's rules hang on. `pose` works out the joints: nearly all the cost, and only for the eye. A character nobody sees is stepped and not posed, and a `pose` never changes what a later `step` gives.
- **The same bits everywhere.** The same steps give the same bits on every machine, in every build, on any number of threads. No clock is read, and chance comes from a seed the caller gives.
- **Nothing takes memory in a frame.** What a character needs is taken when it is made. A function that needs room says so and takes it from the caller.
- **Nothing fails without a word.** What is made from a file or by a caller gives an error that names the joint, clip, line or key. A solver says how far it missed. An event is never lost, however long the step was.
- **Any change may be cut short at any time**, and nothing leaps: what is left behind goes on by itself and fades (`pose.inertia`).
- **Weights go from 0 to 1 and mean the same everywhere**: 0 leaves the pose to the bit, 1 is all of it.
- **What is not finite stops at the door.** Loading, building and binding refuse it.
- **What is a matter of taste is a setting**, a field with its default and its unit in the comment beside it, mostly in a record called `How`. A default that is a length is a part of the rig's height.

## Which one to use

| To | Use |
|---|---|
| Play clips when code says so | `player` |
| Have states, blends by speed, layers, as data that a designer edits | `graph`, `graph.text`, `graph.run` |
| Have the motion itself chosen from hours of capture | `matching` |
| Plant feet on slopes and stairs | `solve.foot` |
| Look or point at something | `solve.aim`; with eyes and blinks `face.gaze` |
| Put a hand on a rail, hold a weapon with both | `solve.two_bone`, `solve.constraint` |
| Reach with a tail, a spine, a tentacle | `solve.chain` |
| Have hands, feet and hips all reach at once | `solve.body` |
| Show a body from a headset and two hands | `solve.tracked` |
| Walk a spider or a robot that has no clips | `solve.gait` |
| Swing hair, ears, straps | `solve.spring` |
| Fit a stride to a speed, a jump to a ledge | `solve.warp` |
| Fall down, be hit, get up | `solve.ragdoll` |
| Use one character's clips on another | `rig.humanoid`, `rig.retarget`; `Edit.on` to bake them |
| Change a clip: cut, mirror, close its loop, plant its feet | `clip.edit` |
| Rig a mesh that has no skeleton | `setup.template`, `setup.fit`, `setup.weights` |
| Find what is wrong with a rig | `setup.check` |
| Show an avatar's expressions, or what a camera saw of a face | `face`; `face.viseme` for speech |
| Have a thousand characters | `crowd`, `rig.lod`; `skin.bake` if none needs a pose of its own |
| Play over a network, go back and replay | `Run.save` and `load`, `pose.packed` |
| Move a menu, a door, a light, a sprite | `value.tween`, `value.timeline`, `value.path`, `value.flipbook` |
| Animate flat characters made of pieces | the same rigs and clips, and `skin.cutout` |

Where more than one would do:

| Use | And not |
|---|---|
| `player`, until there are more changes than can be read on a page | `graph` from the start |
| `solve.two_bone` for an arm or a leg | `solve.chain`, which is for three bones and more |
| `solve.chain` for one end | `solve.body`, which is several times as dear, for goals that pull against each other |
| `solve.order`, for a tool or a character known only from a file | `solve.order` where the character is known: call its solvers, and the program has only those |
| `skin.deform` | `skin.dual`, unless a twist is seen to grow thin |
| The graphics card for skinning, by `Model.palette` | `skin.deform`, unless points are wanted by the program |

## A frame

1. `step`: the player, run or matcher. It gives the way gone, `events` the marks passed.
2. The caller moves the character, by its physics or as it likes.
3. `pose`, if it is seen: `Pose` has each joint in its parent.
4. `Body.renew`, or `Pose.to_model`: `Model` has each joint in the character's space.
5. Solvers, in this order if several: what the hips do (`warp`, `foot`, `body`), then limbs, looks, constraints and drivers, and what swings last. `solve.order` does it so.
6. `face` and `solve.ragdoll`, if there are any.
7. `Model.palette` for the card, or `skin.deform`.

Everything from 3 on touches only this character's own, so each may be on a thread of its own.

A [`solve.Body`](solve.str) is the rig, the pose and the model turned together. A solver changes it through `turn`, `move` and `put`, and both stay right.

## What the program answers

The kit imports `std` and `kit.math` and nothing more. Where the world matters it asks, all questions at once, and the next call takes the answers. So any physics, any threads, any reader of files and any renderer will do.

| | The kit asks | The program answers |
|---|---|---|
| Ground under feet | `Feet.asks`: lines in the world | `hits`: where each met something and which way that faces, or null |
| Ragdolls | `Ragdoll.follow`: where each body is to be, and whether it is held | `take`: where each is |
| Files | `file.source.Source`, `skin.Meshes`, `setup.avatar.Avatar`: interfaces asked while loading | `kit.model.gltf` and `kit.model.vrm` do; so may any other |
| Many characters | nothing: `Crowd.pose(i, …)` touches the `i`th alone | whichever threads, such as `kit.jobs` ([`examples/anim_crowd.str`](../../examples/anim_crowd.str)) |
| Numbers a graph goes by | the names in its text | a record of the program's own, bound by its fields' names |

## Conventions

A rig carries its own (`Rig.axes`, by [`kit.math.axes`](../math/README.md)): which way is up, ahead and right, left- or right-handed, and how long a metre is. **A change is made once, on loading, and never in a frame.** A rig, its clips and its skins must have the same: binding refuses what does not, as it refuses a clip of another rig.

| They differ in | What to use |
|---|---|
| Up, ahead, handedness, metres or centimetres | `source.Want { axes }` on loading; `Rig.into`, `Clip.into` for what is loaded |
| Joints' own axes, along x in one tool and y in another | `rig.retarget` and `rig.mirror` work whatever they are; `setup.orient` sets them by a rule |
| Joints' names | `rig.humanoid` knows VRM's, Mixamo's, Unreal's, Blender's, Biped's and SMPL's, and guesses the rest |
| Arms out or arms down at rest | `Map.align` in `rig.retarget` |
| Matrices for the card, by rows or columns | `Model.palette`, `Model.palette_columns` |
| Faces' and mouths' names | `face.Map` between ARKit's, VRM's and Oculus' |
| Frames or seconds | seconds everywhere; a clip's keys are given by time |

A file that does not say its axes, as BVH does not, is taken to be +Y up, +Z ahead, right-handed and in metres unless the caller says otherwise. `setup.check` warns where that was wrong.

A glTF file should look along +Z, and not all do. `setup.check` tells of one whose left is on the right (`Reversed`); set `file.backward` before loading it, and ask for `source.Want { axes: axes.HOME }`.

**A joint that a clip has no keys for is at rest in it.** Some programs leave it where the last clip put it instead, Blender among them.

Joints are `f32` in the character's own space. Where it stands in the world, and time, are `f64`, and the world is the caller's.

## Modules

A module holds the main thing of its name, and the folder beside it the detail. All begin with `kit.anim.`

### The core

| Module | What it holds |
|---|---|
| `rig` | Joints, names, the pose at rest, sockets, channels, what a skin leans on. `Builder` makes one; parents come before children, and a `Joint` is a type of its own |
| `rig.mask` | How much each joint takes part |
| `rig.humanoid` | Which joint is the hips, a hand, a foot's goal: `guess`, or set by hand |
| `rig.mirror` | Left and right: a pose or a way gone turned about |
| `rig.retarget` | One rig's poses on another |
| `rig.lod` | The joints that matter most in front, for fewer from far away |
| `pose` | `Pose`, each joint in its parent, and `Model`, each in the character's space |
| `pose.mix` | Blending two or many, by mask, what is added, blending in the model |
| `pose.space` | What to blend, and how much of each, for one number or two |
| `pose.inertia` | From one motion to another with one clip playing |
| `pose.packed` | Poses in few bytes, and those of the last seconds |
| `clip` | Frames of the joints that move, channels, marks, the character's way |
| `clip.build` | From keys to a clip |
| `clip.edit` | Cut, join, mirror, make round, make a difference, plant feet, put on another rig |
| `clip.pack` | Fewer keys that say the same, and how far two motions are apart |
| `clip.sequence` | Several clips as one: in, round, out |
| `clip.sync` | Clips blended with their feet in step |

### Playing

| Module | What it holds |
|---|---|
| `player` | A character driven from code: layers, each with a clip, a sequence or a group in step |
| `graph` | States, blends, layers and slots as data. `bind` finds all names once and tells everything that is wrong, with its line |
| `graph.run` | One character's place in a graph: `step`, `pose`, `events`, `play` into a slot, `save` and `load` |
| `graph.text` | A graph as text, read and written; its header has the whole form |
| `graph.trace` | Why it is in this state |
| `matching` | The best next frame out of a library: `Matcher`, and `Query` for searches of one's own |
| `matching.database` | That library, built. It needs starts, stops and turns, not walking and standing alone |

### Solvers

| Module | What it holds |
|---|---|
| `solve` | `Body`, a pose and its model turned together, and `Goal` |
| `solve.order` | All that a setup names, one after another |
| `solve.two_bone` | Arms and legs, exactly |
| `solve.aim` | Look and point, by one joint or several |
| `solve.chain` | Any number of joints to a goal or along a curve |
| `solve.body` | A whole body to several goals |
| `solve.foot` | Feet planted, laid on slopes and let go; the hips go along |
| `solve.gait` | Steps made without a clip, for any number of legs |
| `solve.tracked` | A body from a head and hands |
| `solve.warp` | Stride, direction, slope; a place to be reached at a time |
| `solve.constraint` | Copy, parent, spread a twist, look, lag, stay within |
| `solve.driver` | One joint's pose moves others or a channel |
| `solve.control` | Handles to pose by, both ways: from handles to pose and back |
| `solve.spring` | What swings, with colliders |
| `solve.limit` | How far a joint may turn |
| `solve.ragdoll` | Bodies for physics, and back |

### Making a rig

| Module | What it holds |
|---|---|
| `setup` | All that was decided for one character as text, by joints' names. A section's keys are the fields of the record it fills, so a program's own are read as the kit's are |
| `setup.template` | Ready skeletons: a person, a beast, a bird, a spider; and `Plan` for others |
| `setup.fit` | A template placed in a mesh |
| `setup.orient` | Joints' axes made to agree |
| `setup.weights` | The skin tied to the joints, also of meshes with holes |
| `setup.cells` | A mesh cut into cells, and ways through its inside |
| `setup.paint` | Weights smoothed, mirrored, copied |
| `setup.bodies` | Capsules and boxes for a ragdoll |
| `setup.check` | What is wrong with a rig, a skin or clips, and where |
| `setup.avatar` | What a file says of an avatar: roles, springs, constraints, expressions, eyes |

### Faces, skins, many

| Module | What it holds |
|---|---|
| `face` | Expressions by name, and `Map` from one set of names to another. A set is a text: an artist's own is one like those here |
| `face.viseme` | Mouths in time with speech, from Rhubarb's files or one's own |
| `face.gaze` | Eyes that look, stray and blink |
| `skin` | What each point leans on, how far a mesh reaches, bending it on the processor |
| `skin.morph` | Shapes added to a mesh |
| `skin.dual` | Skinning that keeps its thickness in a twist |
| `skin.bake` | Clips as textures, for crowds without poses |
| `skin.cutout` | Flat pieces: which is seen, and which is in front |
| `crowd` | Who is posed in this frame and with how many joints, and what is shown in between; `Share` for those who do the same |
| `draw` | A skeleton, its goals and shapes as lines |

### Values

These know nothing of rigs, but for `trajectory`. A program with a tween has a tween and nothing else.

| Module | What it holds |
|---|---|
| `value` | `Cursor`, a place in time that goes round or back; `mix` for numbers, rows, turns and records of them |
| `value.tween` | From here to there |
| `value.track` | Keys: values at times, and how one goes to the next |
| `value.marker` | Moments and spans with names |
| `value.timeline` | Many things in order |
| `value.path` | Along a curve, by distance |
| `value.trajectory` | Where a thing was and is heading |
| `value.flipbook` | Frames of a sprite |

### Files

| Module | What it holds |
|---|---|
| `file.source` | Rigs and clips out of any reader |
| `file.bvh` | Motion capture, read and written |
| `file.sanim` | The kit's own file. What is loaded lies in its bytes, which must be kept as long |
| `lines` | What the texts of `graph` and `setup` are made of, and `Faults`, what was wrong with them |

## What it costs

Nanoseconds, on one machine (i5-9600K, one thread), by [`examples/anim_bench.str`](../../examples/anim_bench.str). 64 joints, but for the solvers, which are on a person of 20 and have 235 for putting that in the model.

| | ns | | ns |
|---|---|---|---|
| Sample a clip | 125 | A limb to a goal | 1,100 |
| Blend two poses | 110 | Feet, legs and hips | 4,500 |
| Local to model | 680 | A look by three joints | 2,000 |
| A character, one clip, step and pose | 340 | A chain of 12 | 3,500 |
| Three gaits in step, an arm over them | 1,300 | What swings, 12 | 4,100 |
| The same by a graph | 1,160 | A body to four goals | 27,000 |
| of which the step | 380 | 15 bodies of a ragdoll, there and back | 5,000 |
| A search of 18,000 frames | 24,000 | Expressions on a face | 430 |
| On another person's rig | 2,400 | Skin, a point | 17 |

A thousand characters of 53 joints: stepped in 0.35 ms and posed in 2.3, on six threads 0.06 and 0.57. A frame of 64 joints that turn is 512 bytes.

**A program holds what it calls.** The least use of one module adds from 2 to 123 KB; `file.source` with glTF 215, and `solve.order`, which holds every solver, 264. A tween adds 19. [`tests/measure/kit_anim.str`](../../tests/measure/kit_anim.str) has each module's limit.

## What is not here

| | Is in |
|---|---|
| Quaternions, curves of easing, springs, angles, axes | `kit.math`: `quat`, `ease`, `spring`, `euler`, `axes` |
| glTF and VRM files | `kit.model` |
| Collision and rigid bodies | the program's physics |
| Threads | `kit.jobs`, or any other |
| Drawing | the renderer; the palettes, textures and lines are made here |

**Left to the program**, on purpose: finding which sounds are in a recording; receiving live capture, whose poses go in by `pose` and `rig.retarget` like any others; an editor's windows, whose operations are all here.

**Refused**, though others have it:

- **Calling back into the program** for the ground, for events or in a graph.
- **Priorities of transitions.** They are tried in the order they are written.
- **Names looked up while running.** They are found once, when bound.
- **Crossfades** that play two clips to the end: `pose.inertia` needs one.
- **Matching by a tree.** Looking through all, past boxes that cannot hold a better one, was quicker.

## Working on the kit

- **The kit imports `std`, `kit.math` and itself.** What joins it to another kit belongs in the program, or in a kit made of several.
- **A folder's module imports the one it is named after, never the other way.** The measure of sizes checks both.
- **A new solver is a module**: a record made once and checked, `solve(&body, …)` that returns how far it missed, 0 for a weight of 0 to the bit. If a setup is to name it, `solve.order` learns it.
- **[`kit/tests/anim_whole.str`](../tests/anim_whole.str) is a character with everything** for a long while of whatever chance brings: the same twice, all of it finite, no memory asked for in a frame.
- **[`kit/tests/anim_files.str`](../tests/anim_files.str) holds a figure posed by another program**, and files cut short and changed.
- **Numbers do not say how motion looks.** Try it in `anim_lab`.

- **[`tests/measure/anim_files.py`](../../tests/measure/anim_files.py) takes a folder of `.glb` files** and compares every clip and skin in them with what the specification says, worked out by numpy.

**Not tried yet**: files that did not come through Blender; the ragdoll with `kit.physics`, which has no joints with limits and motors so far.

```powershell
strata test kit/strata.toml --profile anim
strata run tests/measure/kit_anim.str
python tests/measure/anim_files.py <folder>
powershell -ExecutionPolicy Bypass -File tests/run_animation.ps1
```
