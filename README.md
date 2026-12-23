<img align="right" src="docs/strata.svg" alt="" width="104" height="104">

# Strata

**Strata is a systems programming language for x86-64 Windows.** It gives you explicit control over memory, data layout and which declarations cross a module boundary.

The compiler generates machine code and links native executables and DLLs directly. You can start with a single `.str` file and add a project manifest when you need one.

[Get started](#get-started) · [Examples](#examples) · [Language reference](REFERENCE.md) · [Specification](SPEC.md) · [Roadmap](ROADMAP.md)

## A first look

This [uptime utility](examples/uptime.str) calls a Windows DLL directly. The test exercises the time conversion without depending on how long the machine has been running.

```strata
use std.fmt

extern "kernel32.dll" fn GetTickCount64() -> u64

fn hours_and_minutes(ms: u64) -> (u64, u64) {
    let minutes = ms / 60_000
    return (minutes / 60, minutes % 60)
}

up fn main() -> i64 {
    let (hours, minutes) = hours_and_minutes(GetTickCount64())
    fmt.println("Uptime: {}h {}m", hours, minutes)
    return 0
}

test "minutes wrap at the hour" {
    let (hours, minutes) = hours_and_minutes(3_660_000)
    assert(hours == 1 && minutes == 1)
}
```

## Get started

On **x86-64 Windows**, on a processor with the x86-64-v3 instructions (Intel Core since 2013, AMD Ryzen; a program on any other says so and stops), install Git, a Rust toolchain with Cargo that supports the 2024 edition and the MSVC build tools. Rust builds the compiler and its companion checker, [Rails](REFERENCE.md#12-rails-strata-rails). Both crates build without third-party Rust dependencies.

Run these commands in PowerShell. The `Path` change lasts for the current session.

```powershell
git clone https://github.com/isekaishy-jpg/strata.git
cd strata
cargo build --release --locked
$env:Path = "$(Resolve-Path .\target\release);$env:Path"

strata run examples/uptime.str
strata test examples/uptime.str --both
```

`strata run` prints your uptime, for example `Uptime: 3h 25m`. The `--both` flag runs the test in release and debug modes.

You can also keep the executable and inspect its imports. Look for `GetTickCount64` under `kernel32.dll`.

```powershell
strata build examples/uptime.str -o uptime.exe
strata inspect uptime.exe
```

To start a project, run `strata new myapp` in a directory of your choice, then `cd myapp` and `strata run`. The generated `strata.toml` records the entry point and output type.

## How Strata fits together

- **Visibility follows imports.** Declarations are private by default. `up` exposes a name to direct importers. In the [three-module example](examples/strata_layers/), the [middle layer](examples/strata_layers/mid.str) uses `up use base.base_magic` to pass just one name on to the application.
- **Memory management is explicit.** You can pass an allocator to a collection and put `defer` next to its creation to release it on scope exit. [Sorting a vector](examples/vec_and_sort.str) shows the whole lifetime.
- **Errors are part of the type.** `?T` represents an optional value. `T ! E` returns a value or a typed error. Use `try` to propagate an error or `catch` to handle it.
- **Tests live with the code.** `strata test` runs named test blocks. `--debug` adds runtime checks, including bounds and integer overflow. [Rails](REFERENCE.md#12-rails-strata-rails) checks memory access, races and lock order, runs the real program against a guarded heap, reads the code for dropped resources and shared state, and finds lines no test would notice changing.

## Examples

Run these from the repository root after building the compiler.

| Example | What to look for | Command |
| --- | --- | --- |
| [Ridgeline](examples/ridgeline/) | A native Markdown reader, [benchmark viewer](docs/benchmarks.md) and Strata editor with project tabs | `strata run examples/ridgeline` |
| [Color Mixer](examples/color_mixer/) | A native window with RGB sliders and clipboard support | `strata run examples/color_mixer` |
| [PE inspector](examples/pe_inspect.str) | A program that reads its own executable | `strata run examples/pe_inspect.str` |
| [Parallel jobs](examples/jobs_basic.str) | Parallel loops, task dependencies and deterministic reduction | `strata run examples/jobs_basic.str` |
| [Undertow](examples/undertow.str) | A full track synthesized and mixed into a stereo WAV | `strata run examples/undertow.str` |

Browse [all examples](examples/), the [standard library](std/) or the [kits](kit/). Kits are libraries written in Strata for tasks such as [animation](kit/anim/), [physics](kit/physics/), [audio synthesis](kit/synth/) and [Vulkan](kit/vk/).

## Documentation

| If you want to… | Start here |
| --- | --- |
| Learn the syntax or look up a type | [Language reference](REFERENCE.md) · [Specification](SPEC.md) |
| Build, test or inspect a program | [Toolchain guide](docs/toolchain.md) · [Rails](REFERENCE.md#12-rails-strata-rails) |
| Call Windows APIs | [Windows and Vulkan bindings](docs/windows.md) |
| Build a desktop app | [Windows and controls](docs/desktop.md) · [Fonts, text layout and editing](docs/text.md) |
| Use a kit | [What each kit holds](REFERENCE.md#8-first-party-kits-kit) · [Instruments](docs/instruments.md) · [Performer sources](docs/performer.md) · [Production](docs/studio.md) |
| Explore the compiler | [Compiler source](src/) · [Compiler examples in Strata](docs/compiler-examples.md) · [How the tooling is built](docs/tooling.md) · [Graphs, not built](docs/graphs.md) |

To work on the compiler, run `cargo test --release` from the repository root: it covers the compiler, the language and `std`. The kits have tests of their own: run `strata test --both` in `kit`, or `strata test --profile audio` there for one area ([toolchain guide](docs/toolchain.md)). See the [roadmap](ROADMAP.md) and [bug log](BUGS.md) for ongoing work and known issues.
