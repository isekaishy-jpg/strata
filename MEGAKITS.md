# Megakits

A **megakit** is a workspace of kits released as one: one name, one version, one pack and one
install, from which a user takes the whole or only the members they want. It is for a body of
work such as Strata3D, written as many kits that use one another, which should reach its users as
one thing without its kits being welded together.

This document is the design. It says what Strata does today, what other languages do and what
they learned, what a megakit is, the decisions taken, and the milestones that build it.

## What it is for

Strata3D is a renderer, a physics layer, audio, input and the math they share, each a kit, worked
on together in one workspace. Released today, each is a kit of its own:

- **Every kit is a release of its own.** `strata kit pack` checks a kit against installed kits
  alone, so a member that uses a sibling cannot be packed until that sibling is installed at an
  exact version, named in `[dependencies]`. Five kits are five versions, packed in the order they
  use one another, each sibling version bumped by hand when another changes.
- **Versions can drift apart.** A game can take `render 2.0` with `math 1.9`, a combination never
  released together, and the rule that a program has one version of a kit only catches it when
  two kits disagree, not when the combination is simply untested.
- **Welding them into one kit loses the parts.** One kit holding every module makes a game that
  wants only the math take the renderer too, in its dependencies if not in its program, and lets
  any module use any other, so the parts stop being separable.

A megakit keeps the kits as they are written, separate and each with its own modules, and
releases them together: one version for all of them, so `strata3d 2.0` names exactly one
combination, and a game takes `strata3d` whole or `strata3d.math` alone.

## What Strata has today

Read from `src/project/` on 2026-12-15:

- A **kit** is a package whose modules, every file under its `src` folder, are imported as
  `kit.<name>.<module>`; a module in a subfolder is `kit.<name>.<folder>.<module>`
  (`module.rs`). A kit's name comes from one place only: shipped, a workspace member, a dev
  dependency, or installed.
- A **workspace** lists member folders. Every member kit is usable by every other member as it
  is on disk, without declaring it (`workspace.rs`). Program members (`exe`, `gui`, `dll`) live
  beside kit members.
- The **store** holds `kitstore\<name>\<version>\`, one kit each. `resolve` follows each kit's
  `[dependencies]`, and every kit it reaches is importable by the program, not only those the
  program names (`store.rs`).
- A **version** is text compared for equality, and a program has one version of a kit.
- **`pack`** copies one kit and the installed kits it needs into `deps\<name>\<version>\`, after
  checking that it builds with installed kits alone; a package with dev dependencies is refused.
  **`install`** copies what the store lacks, never replaces a version, and refuses the whole
  install if anything would be left without what it needs.

## What other languages do

Three families, and their lessons.

**One package, many libraries.** The parts are released as one, and a user imports the parts.

- **Swift**: a package has many *targets*; those listed as *products* are what users may depend
  on, the rest internal. A user fetches the whole package and names the products they use.
- **Go**: a *module* (one `go.mod`, one version) holds many *packages*. A user imports single
  packages, at the module's version; requirements on other modules are declared once, at the
  module's root, and which packages need them follows from their imports.
- **Haskell**: Cabal 3.0 allows several public libraries in one package, added because
  people split packages only to get several libraries.
- **OCaml** (dune and opam) and **Zig** (one package, several named modules) do the same.

**A facade over separate packages.** Each part is a package with a version of its own, and one
more package depends on all of them.

- **Rust**: facade crates such as `bevy`, re-exporting `bevy_ecs`, `bevy_render` and the rest,
  with features choosing which. Each crate is still published and versioned on its own.
- **.NET**: metapackages, such as `Microsoft.AspNetCore.All`, which ASP.NET Core 3.0 replaced
  with a shared framework: restoring hundreds of packages for one reference was slow, and their
  versions had to be kept in step.
- **Python**: the `azure` meta-package, deprecated in 2020 (5.0.0) after users mixed it with
  separately installed `azure-*` packages at other versions.
- **Java**: aggregator modules (`java.se` is `requires transitive` on the platform's modules),
  and Maven's bills of materials, which keep separately versioned libraries at versions released
  together.

**Lockstep versions over separate packages.** Each part is a package, but all are released at the
same version: Angular's `@angular/*`, and Lerna's *fixed* mode. Nothing stops a user installing
`@angular/core` 17 with `@angular/router` 16; tools warn.

What they learned:

1. **The version decides the rest.** Whatever is versioned together is coupled; giving the parts
   versions of their own brings back the drift the grouping was for, and then a bill of materials
   or a warning to patch it. Go's module and Swift's package avoid it by giving the parts no
   version at all.
2. **Taking a part should cost only that part.** Facades that bring every member make building
   slow, which is why `bevy` grew dozens of features and .NET left its metapackage.
3. **Some members are plumbing.** Swift's split of targets and products exists because a package
   has parts not meant for users.
4. **Dependencies follow imports.** Go declares outside requirements once per module and works
   out from imports which packages need what, so the two cannot disagree.

## The design

### A megakit is a workspace

A megakit is a workspace whose manifest says it is one, with the name and version of the release:

```toml
[package]
name = "strata3d"
version = "2.0"
kind = "megakit"

[workspace]
members = ["math", "render", "physics", "audio", "examples/demo"]

[dependencies]
json = "1.4.0"            # outside kits, for every member
```

A megakit has no modules of its own: its kits are its members. Each member kit keeps a manifest
naming it, `[package] name = "render"` with `kind = "kit"`, and nothing else: no version, which
is the megakit's, and no dependencies, which are the megakit's. A member giving either is an
error naming the megakit. Program members, such as an example or a tool, are worked on in the
workspace as now and are not part of the release.

### One name for a module, everywhere

A member's modules are `kit.<megakit>.<member>.<module>`: `kit.strata3d.render.mesh`. This is
the name in the workspace while the megakit is written, inside the megakit when one member uses
another, and in a game that installed it, so a module has one name wherever it is used and
nothing is renamed at release. The member's name is checked as a kit name is.

A megakit's name is a kit's name for the rule that a name comes from one place: a megakit
`strata3d` and a kit `strata3d` cannot both be used.

### Taking the whole or a part

```toml
[dependencies]
strata3d = "2.0"                  # every member
"strata3d.math" = "2.0"           # or: math, and the members math uses
```

Either form uses the one installed `strata3d 2.0`. Taking a member brings the members it uses,
its *siblings*, and the outside kits they need; taking several members brings the union. A
version is still one per program: `strata3d` at `2.0` and `strata3d.render` at `1.9` is the error
of two versions of one kit, naming both, since a member has no version apart from its megakit's.

What a game may import from what it takes follows today's rule for kits a dependency brings:
importable. Whether that rule should narrow, for kits and megakits alike, is a question apart.

### Siblings and outside kits follow imports

A member uses a sibling by importing it, `use kit.strata3d.math.vec`, and that import is the
whole of the declaration. `pack` works out, from the members' imports, which siblings and which
outside kits each member needs, and writes it into the packed manifest; the store and the
resolver read it there and do not parse source. The megakit's `[dependencies]` are the outside
kits of all members, one version each, as for any program.

Before writing a pack, every member is checked alone, with only its siblings and the outside kits
they need: what checks there is what a user taking that member gets. `strata kit list` and the
pack's output show each member's siblings, so a member quietly coming to use everything is seen.

### Packing, installing and the store

`strata kit pack` in a megakit's folder packs the megakit: its manifest, its kit members, and in
`deps` the outside kits it needs, as for a kit. The store holds it at
`kitstore\<megakit>\<version>\`, its members in folders beneath. `install`'s rules are unchanged:
a version is never replaced, and nothing is copied unless everything can be.

A megakit with dev dependencies is not packed, as for a kit. A game may take a megakit as a dev
dependency, by its folder, and take the whole or members of it as above.

### What does not change

- A program compiles the modules it imports; how much of each reaches the executable is the
  compiler's work, megakit or not.
- A shipped kit, a kit in the store and a workspace member kit behave as now; an ordinary
  workspace is not a megakit.
- `audit` (REFERENCE.md §12) gives one licence and one version for the megakit, and reports a
  removed or changed `up` declaration member by member.

## Decisions (2026-12-15)

1. **A member's modules are `kit.<megakit>.<member>.<module>`**, in the workspace, between
   members and after release alike: one name for a module wherever it is used, and two megakits
   may each have a `math` member.
2. **Imports decide what a member uses.** A member names a sibling by importing it; outside kits
   are named once, in the megakit's `[dependencies]`; `pack` works out each member's siblings and
   outside kits from its imports, as Go does, so there is no list to keep in step with the code.
   A member's manifest gives its name and kind and nothing else.
3. **A member is never released alone.** It is taken from its megakit, `"strata3d.math" = "2.0"`,
   and has no name or version apart from it.
4. **Every kit member may be taken**, for a first version. A member marked internal, used by its
   siblings and not by users, as Swift's targets that are not products, can come later without
   changing what is here.

## Milestones

1. **Megakit manifests and names** (`src/project/`, `src/module.rs`, `SPEC.md`, `REFERENCE.md`):
   `kind = "megakit"`, its members' modules as `kit.<megakit>.<member>.<module>` in the
   workspace, members' manifests holding only name and kind, outside kits from the megakit's
   `[dependencies]`, `strata new --megakit`, and the language server and `strata where` knowing
   the names.
2. **Packing, installing and taking part** (`src/project/store.rs`, `src/project/mod.rs`):
   `pack` working out each member's siblings and outside kits from its imports, checking each
   member alone with them, and writing them into the packed manifest; the store holding a
   megakit at `kitstore\<megakit>\<version>\`; `[dependencies]` taking the whole or
   `"<megakit>.<member>"`, one version either way; `kit list` showing members and their
   siblings.
3. **A kit to prove it** (`examples/`): a small megakit of three members, one using another, and
   a program taking one member, packed, installed and built from the store, in the integration
   tests.

## In practice

M335 (2026-12-15): `kind = "megakit"` makes a workspace a megakit, which must list its members and
has no `entry` and no modules of its own. Its kit members are kits named `<megakit>.<member>`,
which is how an import finds `kit.<megakit>.<member>.<module>`: the four-part name is looked for
before the three-part one, so a module has that one name. A kit member giving a version, or
dependencies of its own, is refused, naming the megakit; the megakit's `[dependencies]` are every
member's. A megakit named as a shipped or an installed kit is refused. Builds and `strata where`
name a member `<megakit>.<member>`. Packing a member alone is refused.

M336 (2026-12-15): `strata kit pack` in a megakit's folder checks each kit member's modules with
everything the workspace sees, and the files they load say which members and outside kits it
imports; each member is then checked with only those, the members they reach and the outside kits
those import, which is what a program taking it gets. The megakit is written with
`[member-siblings]` and `[member-kits]` recording them, its kit members, and its outside kits in
`deps`; its program members stay behind. It is installed whole. A program's `"demo.core" = "1.0"`
brings `demo.core`, the members it reaches, and only the outside kits they import; `demo = "1.0"`
brings every member and the megakit's `[dependencies]`; versions are compared by the megakit's
name. A megakit travels whole in another package's `deps`, whichever of its members are used.

M337 (2026-12-15): `examples/megakit` is `plane`, three kits each using the one before (`point`,
`shape` on it, `draw` on both) and a program beside them. A test builds and tests it where it is,
packs it, installs it, and builds from the store a program taking it whole and one taking
`plane.point` alone; a member that program did not take, and two versions of `plane` by two
members, are refused.

## Sources

- Swift Package Manager: products and targets (`Package.swift`).
- Go Modules Reference: modules, packages and `go.mod`.
- Cabal User Guide: multiple public libraries (Cabal 3.0).
- dune: several libraries in one opam package; Zig: `build.zig.zon` modules.
- Cargo Book: workspaces; Bevy's facade crate and its features.
- ASP.NET Core 3.0 migration notes: the shared framework in place of `Microsoft.AspNetCore.All`.
- PyPI `azure` 5.0.0: the meta-package's deprecation.
- Java Platform Module System: aggregator modules, `java.se`; Maven: bills of materials.
- Lerna: fixed versioning; Angular's lockstep `@angular/*` releases.
