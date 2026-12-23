# How the tooling is built

[Strata](../README.md) · [Toolchain guide](toolchain.md) · [Language reference](../REFERENCE.md)

Reference for Strata `v1.10.2`: the parts around the compiler that find libraries, read projects, decide what to build and run tests. [Working with the toolchain](toolchain.md) says how to use them, and [SPEC.md](../SPEC.md) gives the rules for projects, workspaces and kits. For anything finer, each file under [src/](../src/) opens with what it is for.

## Layers

Each calls only downward.

| Where | What it does |
| --- | --- |
| `src/main.rs` | Calls `cli::run` and nothing else |
| `src/cli/mod.rs` | The table of commands, the one reader of their arguments, the exit status |
| `src/cli/build.rs` | `build`, `run`, `test` and `check`, for one file or for projects |
| `src/cli/testrun.rs` | Runs a test program: a stop fails the test running, and a new process takes the rest |
| `src/cli/testcache.rs` | Keeps test programs and their passes |
| `src/cli/tools.rs` | Every command that does not build a program to keep |
| `src/cli/report.rs` | Status lines and warnings |
| `src/project/mod.rs` | A manifest turned into build requests |
| `src/project/manifest.rs` | Reads `strata.toml` |
| `src/project/workspace.rs` | Members, and the kits they are to one another |
| `src/project/store.rs` | Installed kits: resolve, install, pack |
| `src/project/fresh.rs` | The record beside an output, and whether the output is up to date |
| `src/project/scaffold.rs` | What `strata new` writes |
| `src/driver.rs` | `BuildRequest`, and `build`, which carries one out |
| `src/locate.rs` | Where libraries are, and how a path is shown |

- **One way to compile.** Every compile is a `BuildRequest` given to `driver::build`; `check_program` stops after type checking. The functions in `src/lib.rs` fill one in.
- **One place knows where libraries are.** The module loader, the linter, the language server and the projects all ask `locate.rs`.
- **A file inside a project sees what the project sees**, whichever command is given it: `project::libraries_for` and `import_root_for`.
- **The compiler does not print.** What a person reads comes from `cli/`.

## Where things are kept

| What | Where |
| --- | --- |
| The toolchain | `STRATA_HOME`, used as given; otherwise the nearest folder with a `std` in it, from the program's own folder up to three above |
| Installed kits | `STRATA_KITSTORE`, otherwise `%LOCALAPPDATA%\Strata\kitstore`, as `<name>\<version>` |
| What an output was made from, and the files put beside it | `<output>.built`, beside it |
| That a kit was checked | `strata-check-cache` in the temporary folder |
| Test programs and passes | `strata-test-cache` in the temporary folder, for fourteen days after their last use |
| Constants that took long to work out | `strata-kept-values` in the temporary folder, for as long (SPEC.md, "Constants") |

## Why it is so

- **The search for the toolchain is short** so that a `std` folder near the top of a drive is never taken for it, and the current directory is never searched, so what a program is built from does not depend on where the command ran.
- **The record of an output remembers lookups that found nothing.** An import with no `std.` or `kit.` in front is tried in two places, and a file appearing in the first changes the program without touching any file read before.
- **Files are compared by content**, with a 64-bit FNV-1a hash. It tells an edited file from an unedited one; it is no defence against a file made to collide.
- **The compiler is known by its program file's size and time** beside its version, which does not change from one day's work to the next.
- **A path has two forms.** The canonical one, with `\\?\`, tells whether two names are one file. `locate::display` gives the one a person sees.
- **`run` and `test` print only what the program prints** on standard output; status lines go to the error stream.

## Limits

- A program has one set of kits. A kit may import any of them, declared in its own manifest or not; the mistake shows when the kit is checked alone or packed.
- `-p` picks a member only from the workspace's root folder.
- Shipped kits are folders of modules, with a manifest only where one has `files` to list (`kit/synth`); every other kit keeps its modules under `src`.
- A program is compiled whole. An unchanged output is reused, and nothing smaller is.
- There is no registry: `pack` writes a folder that `install` takes.
- Versions are compared as text, never ordered.
