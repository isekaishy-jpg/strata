# kit.anim: the road

The work that turns today's `kit/anim` into what [DESIGN.md](DESIGN.md) describes. The compiler's own roadmap
is `ROADMAP.md` at the root, and nothing of this kit stands there. Both files here go when the last box is
checked: what holds by then is in the kit's README and in the comments beside the code.

**Rules**

- One at a time, from the top. A milestone may start when those it names after *Needs* are done.
- **Done** means: its modules are built as the design says; the properties the design lists for them are
  tests; what it is timed by is within the design's mark, or the reason is written here; whatever used the old
  module uses the new one, and the old one is deleted in the same change; each imports only what the design's
  list allows.
- Where building shows the design to be wrong, the design is changed in the same change.
- A fault found in the compiler goes to `BUGS.md` or `PERFORMANCE.md` at the root, and is named here if it
  stops the work.
- When a milestone is done, one line goes to the log: the date, what was measured, what differs from the
  design.

## What stands in the way

- [x] **PERFORMANCE.md 124**: work on eight floats side by side falls apart into single ones. For the
      compiler's agent. A2 can be written without it, and is not done until its times are met.
- [x] **Patterns Everywhere (M419)**, which changed files in `kit/anim`.
- [x] **`kit.math`'s** `quat`, `trs`, `ease` and `axes`. A1 can start.

## Core

- [ ] **A1: What it stands on.** `value/track`, `value/spring`, `value/marker`, on what [`kit.math`](../math/README.md)
      has: `quat`, `trs`, `ease`, `axes`. One joint and eight give the same bits.
      *Needs* M419.
- [ ] **A2: Rigs, poses, clips.** `rig`, `pose`, `clip`, `clip/build`, `clip/sample`, `clip/marker`,
      `clip/motion`, and `file/sanim`, in which they are saved. A rig and its clips taken to another
      convention and back. Timed: sampling, local to model, bytes a frame. *Needs* A1; its times need 124.
- [ ] **A3: Files.** `file/source`, `clip/pack`; `kit.model.gltf` gets a document that is opened once
      (`open`), where today each function reads the bytes again; the document has the methods `Source` asks
      for, and no longer imports this kit. Khronos' sample models load and match poses worked out elsewhere;
      files cut short or changed are refused. Cures BUG 417 and PERFORMANCE.md 123. *Needs* A2.
- [ ] **A4: Playing from code.** `rig/humanoid`, `rig/mask`, `pose/mix`, `pose/space`, `pose/inertia`,
      `player`, `player/sync`, `player/sequence`. The five modules a newcomer meets are there, and `anim_lab`
      runs on them. Timed: blending. Cures BUG 416. *Needs* A2.
- [ ] **A5: Skins.** `skin`, `skin/morph`, `skin/dual`, `skin/cutout`, `draw`. `kit.model.gltf`'s document
      gets the methods `Meshes` asks for. Timed: a vertex. *Needs* A2, and N2 for `skin/dual`.
- [ ] **A6: Values.** `value/tween`, `value/path`, `value/timeline`, `value/flipbook`, `value/wiggle`;
      `ui.anim` is gone. Measured: the build of a program that uses a tween and nothing else. *Needs* A1, and
      N6 for `value/path`.

## Characters

- [ ] **A7: Graphs.** `graph`, `graph/run`, `graph/text`, `graph/trace`. A run saved, put back and stepped
      again gives the same bits; a text read and written is the same text. Timed: a whole character. *Needs*
      A4.
- [ ] **A8: The first solvers.** `solve`, `solve/order`, which grows with each solver after, `solve/limit`,
      `solve/aim`, `solve/two_bone`, `solve/chain`, `solve/foot`, `solve/constraint`, `rig/mirror`, and
      `setup` as text, from which a solver's settings are read by name. Goals are met under scaled and turned
      parents; nothing jumps. Cures BUG 414. *Needs* A4, A5.
- [ ] **A9: One rig's motion on another.** `rig/retarget`, `clip/edit`, `file/bvh`. Cures BUG
      415. **After this nothing of the old kit is left**, and the README is written anew. *Needs* A3, A8.

## Workshop

- [ ] **A10: Setting up.** `setup/check`, `setup/template`, `setup/orient`; VRM's roles, springs and
      constraints read from a file. *Needs* A5, A9.
- [ ] **A11: A bare mesh.** `setup/fit`, `setup/weights`, `setup/paint`. A mesh without a skeleton walks, from
      a few points placed by hand. Measured: the size of cells. *Needs* A5, A10.
- [ ] **A12: More solvers.** `solve/spring`, `solve/warp`, `solve/body`, `solve/driver`, `solve/control`,
      `solve/gait`, `solve/tracked`, and `value/trajectory`, which `warp` reads. *Needs* A8.

## Scale and polish

- [ ] **A13: Many.** `rig/lod`, `crowd`, `skin/bake`, `pose/packed`. The same bits however the characters are
      divided; an example divides them by `kit.jobs`. Timed: 1,000 characters. *Needs* A5, A7, and N2 for
      `pose/packed`.
- [ ] **A14: Matching.** `matching`, `matching/database`, by itself and into a `graph`'s slot. Measured: a
      search, and runs of 16 and 64 frames. *Needs* A7, A12.
- [ ] **A15: Faces.** `face`, `face/viseme`, `face/gaze`. *Needs* A5, A8.
- [ ] **A16: Ragdolls.** `solve/ragdoll`. *Needs* A8; getting up is tried with A14. With our own physics it is
      tried when `kit.physics` has joints with limits and motors, which it has not; until then against bodies
      in the test.

## Log

