# Working with the Strata toolchain

[Strata](../README.md) · [Language reference](../REFERENCE.md) · [How the tooling is built](tooling.md)

Follow the [build instructions](../README.md#get-started) first. Run these examples from the repository root unless indicated otherwise. Use `strata --help` for the complete command list.

## Find the libraries

`strata where` shows which toolchain, standard library and kits are active. If you move the executables away from the checkout, keep `strata.exe` and `strata-rails.exe` together and set `STRATA_HOME` to the directory containing `std/` and `kit/`.

## Build a program or library

~~~powershell
strata check examples/uptime.str
strata run examples/uptime.str --debug
strata build examples/uptime.str --debug -o uptime.exe
strata build examples/color_mixer
strata build examples/mathlib.str --dll -o mathlib.dll
strata build examples/hello.str --obj -o hello.obj
~~~

Every program and DLL gets a `.pdb` beside it, for a debugger and for the places a crash names. Debug builds include runtime checks, and keep named locals where a debugger can read them. The [Color Mixer manifest](../examples/color_mixer/strata.toml) sets `kind = "gui"`. For a single source file, use `--gui`. The `--stack` option sets the stack size, for example `--stack 8MiB`.

A DLL also gets a `.lib`, which Visual C++ and Rust's `#[link]` are given to call it. Python, C# and `zig cc` need only the DLL.

If you already have AMD64 COFF objects and no project, package them in a static library and link it with your entry point.

~~~powershell
strata ar create libmath.lib a.obj b.obj
strata ar list libmath.lib
strata link main.obj libmath.lib -o app.exe
~~~

## Call a DLL you ship

Put the DLL, and any it needs, in a folder of the project, and list the folder in `strata.toml`:

~~~toml
[package]
name = "player"
version = "0.1"
files = ["dlls"]
~~~

An `extern` that names one of them then means that file. `strata build` copies the folder beside the program, which loads the DLL from it before `main`; `strata run` and `strata test` use it where it lies. A misspelled function is an error when compiling. Nothing has to be installed, and no import library is needed. A DLL that is not listed is looked for as Windows does: beside the program, then in Windows' own folders.

## Join C code into the program

Build the C file once, with any C compiler, and list what it makes in `strata.toml`:

~~~toml
[package]
name = "notes"
version = "0.1"
objects = ["native/sqlite3.obj"]
~~~

~~~strata
extern "obj" fn sqlite3_libversion_number() -> i32
~~~

`strata build`, `strata run` and `strata test` join it in. Nobody who builds the project needs a C compiler or Visual Studio: what the C code calls is found in Windows' own `ucrtbase.dll` and `kernel32.dll`, or in a DLL one of the program's `extern`s names. A kit lists its object files the same way, and a program that uses the kit writes nothing.

For `cl`, the defaults are right: `cl /c /O2 sqlite3.c`. For Zig: `zig cc -c -O2 sqlite3.c -o sqlite3.obj`. A name that is found nowhere is an error with the file that wants it. One cause is Zig's headers, whose `printf` and `snprintf` are in a library of its own: compile that file with `cl`, or call `__stdio_common_vsprintf`. C++ needs more than Windows has; build it as a DLL.

## Inspect a build

~~~powershell
strata ir examples/uptime.str
strata disasm examples/uptime.str --lines
strata dump examples/uptime.str
strata inspect uptime.exe
strata bench examples/bench_sieve.str --runs 5
~~~

Use `ir` to see the optimizer's output, `disasm` to read the instructions, with `--lines` beside the source line each came from (the program is the same with it; `--debug` shows the lines of a debug build), and `inspect` to check the executable's sections and imports. The sieve benchmark reports compile time, executable size and runtime on your machine.

## Work on a module

~~~powershell
strata fmt examples/uptime.str --check
strata lint examples/uptime.str
strata symbols examples/uptime.str
strata doc std/vec.str -o vec_api.md
~~~

`strata fmt FILE --write` formats in place. Configure your editor to start `strata lsp` for the language server. To scaffold a library in a directory of your choice, run `strata new mykit --kit`. Use `strata kit install mykit` to add it to the local store and `strata kit list` to check the installation.

## Release several kits as one

Kits that use one another can share one version and one install as a *megakit*. `strata new plane --megakit` makes one with a member called `core`, and [examples/megakit](../examples/megakit/) is a finished one with three kits and a program.

~~~powershell
strata kit pack examples/megakit -o out/plane
strata kit install out/plane
strata kit list
~~~

A program takes all of it, or one member with whatever that member imports.

```toml
[dependencies]
plane = "1.0"             # every member
"plane.point" = "1.0"     # or only this one
```

Members import each other by the name everyone uses, `kit.plane.point.point`, and that import is the whole declaration: `pack` works out from the imports what each member needs. A member's manifest gives its name and `kind = "kit"` only, since the version and the outside kits are the megakit's. [SPEC.md](../SPEC.md#projects-workspaces-and-kits) has the rules.

## Tests beside the code

Save the following module as `stack.str`. Its test-only import and helper stay out of normal builds.

```strata
//! A stack of numbers.

use std.mem
test use std.testing

up type Stack = { items: ^i64, len: i64, cap: i64, alloc: mem.Allocator }

up fn Stack.new(alloc: mem.Allocator, cap: i64) -> Stack {
    return Stack { items: mem.alloc_array[i64](alloc, cap), len: 0, cap: cap, alloc: alloc }
}

up fn Stack.push(self: *Stack, v: i64) {
    assert(self.len < self.cap)
    self.items[self.len] = v
    self.len += 1
}

up fn Stack.free(self: *Stack) {
    mem.free_array[i64](self.alloc, self.items, self.cap)
}

// =================================================================================
// Tests
// =================================================================================

test fn filled(n: i64) -> Stack {
    var s = Stack.new(&testing.alloc, n)
    loop i in 0..n { s.push(i * i) }
    return s
}

test "a stack keeps what is pushed" {
    var s = filled(4)
    defer s.free()
    assert(s.len == 4 && s.items[3] == 9)
}

test "a full stack refuses another" expects panic("assert(self.len < self.cap) failed") {
    var s = filled(2)
    s.push(5)
}
```

Run `strata test stack.str --both` for release and debug builds. To select one test by name, run `strata test stack.str refuses`. The testing allocator reports leaks. A `bench "name" { ... }` beside the tests times what is in its loop over `testing.rounds()`: `strata bench examples/openpbr_bench.str` shows five, with the change since you last ran them. See the [testing reference](../REFERENCE.md#11-testing) for output comparisons, caches and test isolation.

## Work on the compiler

Run `cargo test --release` from the repository root for the Rust suites and the Strata tests of the language and `std`, and `strata test --both` in `kit` for the kits' tests. `strata test --profile audio` there runs one area's; the areas are in [`kit/strata.toml`](../kit/strata.toml). [Rails](../REFERENCE.md#12-rails-strata-rails) provides additional checks. The [Python tools](../tools/check/) can fuzz the compiler, compare output against an earlier run and measure build times.

~~~powershell
python tools/check/check.py fuzz target/release/strata.exe
python tools/check/check.py examples target/release/strata.exe --save runs/new --against runs/old
python tools/check/check.py ctime old/strata.exe target/release/strata.exe
~~~

The comparison commands assume that you have saved a baseline in `runs/old` and kept the older compiler in `old/strata.exe`.

`tools/measure.py` says how fast what the compiler makes runs, how large it is and how long it takes to make: kernels beside `rustc`'s, particles and culling beside wide instructions written by hand, what a program asks of `std` most (sorts, maps, numbers, text, a channel) beside Rust's library, every function of `std.math` beside the C runtime's, the code size of a fixed set of programs, and a million lines built. Each value is set beside the last recorded on the same machine. The kernels and layouts are timed with their functions at four places in a line of 64 bytes, since a loop may be slower for nothing but where it is: `placed` is how much the worst place costs, and `same code` marks a time that changed where the instructions did not. A change to the optimizer, the code generator or `std.math` is run through it before and after, and `--record "what changed"` keeps the results in `tests/measure/results.jsonl`.

```powershell
python -I tools/measure.py kernels layouts
```

`tests/codegen/` holds Strata files whose comments say which instructions a line or a function must and must not become (`// asm: imul=1, !push*`), read from `strata disasm --lines` by `cargo test`. A change to what is written lands with one. `whole_numbers.str` there says how to write them.
