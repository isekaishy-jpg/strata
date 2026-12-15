# Tooling: how it is built and what is left

Status: built and landed on 2026-12-09 (`ROADMAP.md` M239). The rules a user needs are in
`SPEC.md`, under "Projects, workspaces and kits". This file records how the code is laid out,
why it is that way, what is known to be missing, and what the next step would be.

## Layout

Each layer calls only downward.

```
src/
  main.rs            a shim: calls cli::run
  cli/
    mod.rs           the command table, the one argument reader, exit status
    report.rs        status lines and warnings
    build.rs         build, run, test, check; file or project
    tools.rs         new, fmt, lint, doc, bench, lsp, symbols, ir, disasm, dump, inspect,
                     link, ar, kit, where
  project/
    mod.rs           Project: a manifest turned into build requests
    manifest.rs      the strata.toml reader
    workspace.rs     members and their kits
    store.rs         the kit store: resolve, install, pack
    fresh.rs         the record beside an output, and the up-to-date check
    scaffold.rs      what `new` writes
  driver.rs          BuildRequest, BuildResult, build(), the build key
  locate.rs          where library code is, and how a path is shown
  (the compiler stages and the other tools are where they were)
```

- `locate.rs` is the only place that knows where the standard library, the shipped kits and
  the kit store are. The module loader, the linter, the editor support and the project layer
  all ask it.
- `driver::build` is the only way anything is compiled. The `compile_*` and `check_*` functions
  in `src/lib.rs` are fixed settings of a `BuildRequest`, kept so existing callers are unchanged.
- `project::libraries_for(file)` answers "where does code come from for this file", so a single
  file checked or linted inside a project resolves imports as the project's build does.
- The compiler never prints. Everything a person sees comes from `cli/`.

## Why it was done

`BUGS.md` item 19 (a project rebuilt every time) turned out to be one symptom of project tooling
that had never been designed. Examining it also found three faults, all fixed and tested:

- **28.** A `std` folder in the current directory replaced the standard library. Shown by test:
  one added line in a planted `std/io.str` ran in the built program.
- **29.** A manifest could write its output anywhere (`out = "../../x.exe"`) and misspelt
  settings were silently ignored.
- **30.** A failed assertion stored the build machine's full source path in the program.

## Measurements

Build times before this work, best of five, release compiler:

| Program | Own lines | Build |
|---|---|---|
| `examples/self_stage2_compiler.str` | 1,060 | 108 ms |
| `examples/window_app` | 48 | 284 ms |
| `tests/textarea.str` | 610 | 309 ms |
| `examples/ui_workbench` | 391 | 528 ms |

Time follows the kits a program uses, not its own size. The up-to-date check for
`examples/ui_workbench` (about 100 source files) costs roughly 25 ms beyond starting the program.

## Decisions worth knowing when changing this code

- **The search for the toolchain is short.** The compiler program's folder and three above it:
  enough for `bin`, `target\release` and a test program in `target\release\deps`. A `std` folder
  near the top of a drive is never taken for the toolchain's. `STRATA_HOME` is used exactly as
  given, with no fallback.
- **A lone `std` or `kit` is an ordinary name.** Only `std.x` and `kit.x.y` mean library code.
- **A path has two forms.** The identity form (canonical, with `\\?\` on Windows) is kept inside
  the compiler and in the up-to-date record. `locate::display` is what a person sees: relative to
  the current directory when inside it, otherwise in full without the prefix.
- **The up-to-date record remembers lookups that found nothing.** An import with no `std.` or
  `kit.` prefix is tried in two places; a file appearing in the first changes the program
  without touching any file read before.
- **The compiler is identified by its program file's size and time**, since its version number
  does not change from one day's work to the next.
- **A kit in the store is its manifest and its `src` folder.** That is what is installed, packed
  and compared. Nothing else in a kit's folder travels.
- **Checks are their own setting** in a `BuildRequest`, separate from debug information. Only
  `--debug` turns them on today; a strict flag would be one line.
- **`run` and `test` print only what the program prints.** `build` and `kit` print status lines.

## Known limits

- **One set of kits per program.** A kit can import any kit the program has, whether or not the
  kit's own manifest declares it. The mistake is caught when the kit is checked on its own or
  packed, not when a program using it is built.
- **Kits are checked on every build.** A kit builds to no file, so it has no record to be up to
  date against.
- **`-p` picks a member only from the workspace's root folder.** Inside a member, a command
  applies to that member.
- **Shipped kits are flat folders with no manifest and no `src`.** Every other kit keeps its
  modules under `src`.
- **The content hash is 64-bit FNV-1a.** It tells an edited file from an unedited one. It is not
  a defence against a file made to collide on purpose.
- **Scripts that read the old output may need changing.** Status lines moved to the error stream
  and are worded differently, an option a command does not have is now refused, and a project's
  output moved from `build\name.exe` to `build\release\name.exe`. Files left at the old place
  under `examples/*/build` are stale and can be deleted.

## Not built

- A setup command to put `strata` on `PATH`.
- A registry or a `get` command. A packed folder is a registry with the network left out: a
  `get` would download one and install it.
- Ordering of versions ("at least this version"). Versions are matched exactly.
- Shared settings across a workspace, a strict flag, an installer.

## The next step, if build times start to hurt

What exists is an up-to-date check, not a cache. Three levels are possible:

1. Is the last output still good? Built.
2. Remember several outputs by key, so switching back to an earlier state costs nothing. Tooling
   only, and small: `BuildRequest::key` is already a single value.
3. Reuse the compiled form of a kit across builds and projects. This is the one that would
   matter, since most of a small program's build time is kit code that never changes. The
   tooling is ready: a complete key, a complete input list, one path every build takes, and
   installed kits that never change. The compiler is not: it compiles whole programs only.
   Separate compilation of kits is a compiler design item of its own (what a kit exposes to its
   users, generic code, functions folded into their callers) and deserves the same treatment the
   register allocator got: measure, research, then design.

## Not verified

- That Rust, Go and Zig find their libraries relative to the program and keep third-party code
  in a per-user folder was written from memory.
- Debug information for a `dll` is now requested when a `dll` project is built with `--debug`.
  The linker accepts it; the result has not been opened in a debugger.
- The store commands have been tested with stores in temporary folders, never against the real
  `%LOCALAPPDATA%\Strata\kitstore`.
