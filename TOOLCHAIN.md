# Files, Crashes, DLLs and Object Files

A design, worked out with the user on 2026-12-22, for what surrounds a Strata program: the files
it carries and the files beside it, what Windows shows of it, what it says when it crashes, and
how it is joined to code in other languages. Nothing here is built. When it is, what it says goes
into SPEC.md, REFERENCE.md and `docs/`, and this file is retired.

What the user decided is under "Decisions". What was settled by survey and by the rule (the size of
a program counts for less than its speed when it runs, the speed of the build, and a form a reader
or a model would guess) is set apart after it, so that it can be overruled alone. Measurements were
taken on v1.9.7, Windows 10, in scratch.

## What there is today

| Wanted | Today |
|---|---|
| A file's contents in the program | nothing; pasted into the source by hand |
| Files beside the program | nothing; `examples/ridgeline` and `examples/audio_studio` each copy theirs with a `build.ps1` |
| An icon, a version, a description | nothing; a program has no `.rsrc` section |
| Paths past 259 characters | refused (BUG 408) |
| A crash in a release build | ends with the system's code (`0xC0000005`) and no words, but for a stack overflow and a write to a constant |
| A DLL the program needs | called by name; it has to be put right beside the program, by hand |
| An object file in a project | refused by `strata build`; `--obj` and then `strata link`, by hand, and only for C that calls neither Windows nor its own runtime |
| `extern "foo.lib"` | builds a program that cannot start (BUG 407) |
| A DLL for others to use | the `.dll` alone |

## The design

### A file inside the program: `embed`

```strata
let ICON: []u8 = embed("ridge.ico")
let CSS: str = embed("theme.css")
```

`embed("path")` is the file's contents, as if they had been written there as a literal. Like a text
literal it is a `str` where nothing says otherwise and a `[]u8` where that is wanted, and it cannot
be written to.

- The path is a literal, relative to the source file it is written in, and stays inside the
  package. One that leads out of it is an error, as is a file that is not there; both name the
  full path that was looked for.
- It works when compiling as it does when running: a fixed value may be made from one.
- The contents go into read-only data once, however many places embed the same file, and start on
  a 16-byte boundary, so that they can be read as wider numbers (a compiled shader is).
- An embedded file counts as a source file read: a change to it makes the output, and a cached
  test, out of date.
- `strata kit pack` takes a kit's embedded files with it.
- One file at a time. A folder is under "Left for later".

It must not be built as an array of numbers. The same bytes in source take 5.5 s to compile at 4 MB
written as an array, and 0.14 s as text; `embed` should be no slower than the text.

### Files beside the program: `files`

```toml
[package]
name = "ridgeline"
files = ["theme.css", "instruments"]
```

Each entry is a file or a folder of the package, relative to its `strata.toml`; a folder is taken
whole. `strata build` puts them beside the program under the same paths. A program finds one
through a single function, and never by the current directory:

```strata
let css = try env.file("theme.css", &arena)          // the full path, to open
let kick = try env.file("kit/synth/factory/kick.wav", &arena)
```

- **A kit's files** go in a folder of the kit's own, `kit\<name>\`, and are named that way
  everywhere: `kit/synth/factory/...`. This is how the synth kit's callers spell them already. A
  kit states its `files` in its own manifest, and they come along with any program that imports a
  module of it. A kit shipped with the toolchain has no manifest today and gets one when it has
  files to state.
- **`strata build` copies** what has changed since last time and takes away what it put there and
  is no longer listed. It touches nothing it did not put there.
- **`strata run` and `strata test` copy nothing.** They tell the program where each package's own
  folder is, and files are found in place, DLLs included. A test program runs from a cache folder
  under `%TEMP%`, where nothing is beside it.
- `env.file` says where the file should be; opening it is what says it is missing.
- A file listed that does not exist stops the build. `strata kit pack` takes the listed files;
  today it takes only what is under `src`.

After `strata build`, the output folder is what is shipped, less the `.pdb` and the `.built`
record. For scale: the synth kit's sounds are 285 files and 86 MB, and copying them took 0.4 s.

### What Windows shows of a program

```toml
[package]
version = "1.2.3"
icon = "ridge.ico"
description = "A mountain editor"
```

`icon` and `description` are new; `name` and `version` are there already. They go into a `.rsrc`
section, which the compiler writes itself: an icon, a version block and a manifest, and nothing
else. Strata does not read `.rc` files.

- A version is any text, and is shown as written. Windows also wants four numbers: they are the
  numbers the text starts with, and 0 for the rest.
- **Every program gets a manifest**, a project's or a single file's. It says the program handles
  display scaling for itself (per monitor, version 2), names the versions of Windows it knows, and
  says it takes long paths.
- A `dll` gets the version block and no icon.

| Added to a 9,728-byte program | Bytes |
|---|---|
| The manifest | 512 |
| The manifest and the version block | 1,024 |
| Those and a 12 KB icon of seven sizes | 13,824 |

### Long paths

The cure for BUG 408 is in `std.fs` and not in the manifest, which serves only where a setting of
Windows is on. A path too long for Windows as it stands is made absolute, its `/` turned to `\`, and
given the `\\?\` prefix (`\\?\UNC\` for one on the network) before Windows sees it. Go and Rust do the
same. The limit to go by is 248 characters, which is what making a folder allows, and not 260. One
function does it for `std.fs`, `std.mmap` and whatever else opens a path; a short path pays for one
comparison. Text that came from the program is never shown back to it with the prefix on.

### A crash

A release program that crashes says so, on standard error:

```
the program crashed: error 0xc0000005, reading address 0x0
    main.deep +0x1e7b
    main.main +0x1ecc
```

- **What is printed:** the system's code and what it means where that is known, the address read
  or written, then each call, innermost first, as the function's name and its place in the
  program. `panic` prints its message and line as it does today, and then the same calls.
- **The system's code is still what the program ends with**, so whatever starts it, and Windows'
  own crash reports, see what they see now.
- **A windowed program** (`gui`) has no standard error anyone sees, and shows the same text in a
  message box.
- **Every build writes the `.pdb`**, a release build too. It stays with whoever built the program,
  and turns a place into a file and line. It is named for the program.
- A `--debug` program goes on as it does today, with files and lines.
- It is an exe's business alone. A DLL is a guest in another's process, and installs nothing.

It is done with the filter Windows calls for an exception nobody handled
(`SetUnhandledExceptionFilter`), so code that handles its own exceptions never meets it, and a debugger
comes first. The handler every program has today for stack overflow and writes to constants is a
different one, called first and for every exception; it stays as it is, and prints the calls too
where the stack left to it allows.

| The trace shows | Added to the program | Of 270 KB |
|---|---|---|
| Places only | 512 bytes | 0.2% |
| **Names as well** | about 3% | 9 KB |
| Files and lines as well | about 11% more (an estimate) | 29 KB more |

Names were chosen: whoever is sent the text, a person or a model, can read it without the `.pdb`.
Nothing runs until a crash but one call when the program starts, about 5 µs. Two things to say in
the documentation: a function put in line shows under the name of its caller, and the names can be
read by anyone who has the program.

Recording lines changes no code: with and without them, the listings of `physics_bench` and
`ui_showcase` are the same to the instruction. What writing the `.pdb` adds to the time of a
release build is not measured, and is to be when it is built.

### Code in other languages

It comes in as a DLL, generally, or as an object file. The code says which, in the two forms there
are today, and the manifest says where the files are:

```toml
[package]
files = ["dlls", "theme.css"]
objects = ["native/sqlite3.obj"]
```

```strata
extern "lua54.dll" fn lua_gettop(L: *u8) -> i32
extern "obj" fn sqlite3_libversion_number() -> i32
```

A kit states its own in its own manifest, and a program that uses the kit writes nothing. Neither
form needs Visual Studio or any other tool on the machine that builds: Strata reads what it needs
out of the DLLs themselves. Whoever makes an object file from C needs a C compiler; a kit ships it
made.

#### DLLs

- **A DLL named in `extern` is looked for among the package's `files`**, by its name, in the folders
  listed there as well. Found, it is the program's own, and stays in its folder. Not found, it is
  Windows' to find, as today: `kernel32.dll` and the rest are imported as they are now.
- One package listing two DLLs of one name is an error, and both paths are given.
- **The program's start-up code loads its own DLLs** before `main`, by their full path, so that nothing
  else of that name is picked up. Another DLL that one needs is found in the same folder. Windows
  cannot do this by itself: it looks beside the program and not in a folder there, and with the
  folder written in the import it finds the DLL but not that DLL's neighbour.
- **A function's place in the DLL is noted when building**, and start-up only checks that the name at
  that place is the one wanted. In another version of the DLL it may not be, and the function is then
  looked up by name.
- A function the listed DLL does not have is an error when compiling.
- A DLL, or a function in it, that is gone when the program starts is named in a message, the way a
  crash is shown, and the program ends.
- A call afterwards goes through a table, as a call to any DLL does. `extern "x.dll" var` works in the
  same way.
- **A Strata DLL that needs another** keeps Windows' way, since a DLL cannot safely load one while it is
  being loaded itself. If a Strata program loads it from a listed folder, its neighbours are found.

Timed with a DLL of 200 functions:

| At start-up | Time |
|---|---|
| Windows opening the DLL, whoever asks | 176 µs |
| 200 functions asked for by name (`GetProcAddress`) | 178 µs |
| **200 functions checked at their noted places** | **0.8 µs** |
| For comparison, 200 of `kernel32`'s found by Windows in a program's imports | 35 µs |

#### Object files

`strata build`, `run` and `test` join the files in `objects` into the program themselves; there is no
second command. `strata link` stays, for joining by hand and for a file built without a project. An
entry is an `.obj`, or a `.lib` of them. A `.lib` that only names a DLL's functions is refused, and
the message says to list the DLL in `files`.

**What an object file may call.** Each name it wants is looked for in turn:

1. in the program's other object files;
2. in Strata, which has the few small helpers a C compiler calls on without being asked: the stack
   check and its cookie, the probe for a large stack frame, the mark for floating point;
3. in the DLLs the program names in `extern`;
4. in `ucrtbase.dll`, which is the C runtime and part of Windows 10, and in `kernel32.dll`.

A DLL carries the list of its own functions, and the linker reads it there; no import library is
needed. A name found nowhere is an error that gives the name and the file that wants it. The
libraries an object file asks for by itself (`/DEFAULTLIB`) are passed over.

Tried with the whole of SQLite, no library of Visual Studio's in reach, and a real query run:

| SQLite built by | Names wanted | In `ucrtbase` and `kernel32` | Result |
|---|---|---|---|
| MSVC, its defaults (`/MT`) | 88 | 82 | works |
| `zig cc` | 78 | 77 | works |

Microsoft's linker stood in for Strata's there, given only names read from the two DLLs. Strata's
linker has to learn it: `__imp_` names, a DLL's list of functions, the helpers, and symbols that are
undefined with a size (`common`), which it takes today for missing ones.

- **C++ is not promised.** Its library and part of its runtime are not in Windows, and nothing here
  runs C's start-up code, which is what builds a C++ file's global objects. Such a library is taken
  as a DLL.
- A program with `objects` goes through the linker that joins object files, and any other keeps the
  direct way it has now. The icon, the crash report and the `.pdb` have to work through both.

**A file name in `extern` ending in `.lib` or `.obj` is an error when compiling** (BUG 407), where today
it is taken for a DLL's. The message gives the two forms: the `.dll`'s name, or `extern "obj"` with
the file in `objects`.

### A DLL for other languages

`strata build --dll` writes `name.lib` beside `name.dll`: an import library, naming the DLL and what
it exports, with no code in it (1.6 KB for one function). It writes no `.h`. A header is never
needed to link: a C caller can declare the function itself.

Tried with a Strata DLL of one function:

| Caller | The `.dll` alone | With the `.lib` |
|---|---|---|
| Python `ctypes`, C# `DllImport`, Rust `raw-dylib`, C `LoadLibrary` | works | not needed |
| C by `zig cc` (MinGW's way) | works, given the `.dll` itself | not needed |
| C by MSVC, ordinary linking | fails, `LNK1107` | works |
| Rust, ordinary `#[link]` | fails, `LNK1181` | works |

### Build steps

**A build never runs a project's code.** SPEC.md says it, and it stays. What has to be made first,
such as a compiled shader, is made by an ordinary Strata program that is run when its sources
change; `embed` or `files` takes the result. Go keeps `go generate` apart from `go build` in the same
way, for safety; Rust runs build scripts, and is still at work on how to contain them.

### Two commands

- `strata clean` removes the `build` folder of the project or workspace it is run in, and nothing
  else. Outside a project it is an error.
- `strata kit remove <name> [version]` removes an installed kit from the store. With several versions
  there it wants one named, and lists them.

## Decisions

The user's, 2026-12-22:

1. `embed`, `files` in the manifest, and `icon` and `description`, as one piece of work.
2. A release program prints what went wrong and the calls that led there, with functions' names, and
   keeps the system's code. Lines stay in the `.pdb`.
3. Code in other languages comes in as a DLL, generally, or as an object file. The manifest says where
   they are, DLLs may be kept in a folder, and `strata build` does the joining. What works is what
   works with no Visual Studio on the machine: Strata stays self-contained.
4. `--dll` writes the `.lib` that other languages need to link, and no `.h`.
5. A build never runs a project's code.
6. `strata clean` and `strata kit remove`.
7. Not yet: an installer and releases to download, and all work on editors, highlighting included.

## Settled by survey and by the rule

- **`embed`** is the word C, Go and Zig use. The path is relative to the source file as in Rust, and
  kept in the package as in Go; D asks for a flag to the same end.
- **One function to find a file.** Swift generates one and Bazel provides one, so that no program
  guesses where its files are.
- **A folder for each kit's files.** D copies every package's files into one folder, and its users have
  had trouble with it.
- **`run` and `test` find files in place**, so that a program using the synth kit does not copy 86 MB to
  be tried.
- **Three things written into `.rsrc`, and no `.rc` compiler.** Zig put one in its toolchain and has
  since taken it out into a package.
- **Go's way with a crash** and not Rust's or Zig's, which say nothing in a release build.
- **`files` for DLLs, and no setting of their own**: it already means what ships with the program.
  Object files have a list because they do not. D's manifest keeps the same two lists; C3 names
  libraries and folders in its project file; Rust leaves both to build scripts, and its users copy
  DLLs by hand.
- **A DLL loaded at start-up and not at its first use**, so that a missing one shows at once.
- **Windows' own DLLs left as they are.** Telling Windows where each function sits would save about 2
  µs in a program of 20, and only on the version of Windows it was built on.

Nothing is left open.

## What must change

- **Compiler and linker:** `embed`; the `.rsrc` section; the crash report and its table of names; the
  `.pdb` on release builds; an import library written with a DLL; the program's own DLLs loaded
  at start-up; object files joined by `build`, with names found in DLLs; the error for a file name
  ending in `.lib` or `.obj` in `extern`.
- **Projects:** `files`, `objects`, `icon` and `description` in the manifest; copying; what `kit pack`
  takes, which is all that these name; what makes an output out of date, which is a change to any
  of it; the two commands.
- **`std`:** `env.file`; long paths, in one place.
- **Examples and kits:** Ridgeline's and Audio Studio's `build.ps1` give way to `files`; the synth kit
  gets a manifest; callers that open `kit/synth/...` by the current directory use `env.file`.
- **Tests:** each caller in the table of DLLs that the machine has; a DLL in a folder, listed
  by a program and by a kit, with a neighbour it needs, under `build`, `run` and `test`; the same DLL in
  a version whose functions have moved, and in one that lacks a function; SQLite built by MSVC and by
  `zig cc`, joined and queried, reading and writing a file as well as in memory; a crash on another
  thread, in a windowed program, and with the stack nearly gone.
- **Benches:** `embed` at 4 MB against the text literal; the `.pdb`'s cost to a release build; a
  program's size before and after.

It closes BUGS 407 and 408.

## Left for later

- Embedding a folder. Go, Odin and others have it; nothing here has asked for it.
- An import library for a DLL that has none, made from the DLL.
- A DLL opened at its first use. Opening one of Windows' costs far more than finding what is in it:
  `winmm` adds 0.8 ms to a start, `user32` 3.4 ms. A program that seldom needs one can open it with
  `std.dynlib` today.
- A program's own manifest text, for one that must ask to run as an administrator.
- The installer, releases to download, and work on editors (decision 7).

## Sources

- Embedding: [Rust](https://doc.rust-lang.org/std/macro.include_bytes.html),
  [Go](https://pkg.go.dev/embed),
  [C23 in GCC](https://gcc.gnu.org/onlinedocs/cpp/Binary-Resource-Inclusion.html),
  [Nim](https://sources.debian.org/src/nim/2.2.0-1/lib/system/compilation.nim).
- Files beside: [D's `copyFiles`](https://dub-registry.netlify.app/dub-guide/recipe) and
  [the trouble with it](https://lists.puremagic.com/pipermail/digitalmars-d-learn/2019-December/110632.html),
  [Swift](https://github.com/apple/swift-evolution/blob/main/proposals/0271-package-manager-resources.md),
  [Bazel](https://bazel.build/concepts/runfiles).
- Icon and version: [Zig's compiler moved out](https://codeberg.org/ziglang/zig/pulls/37933),
  [Rust's `winresource`](https://docs.rs/crate/winresource/latest),
  [Go's `goversioninfo`](https://github.com/tmm1/goversioninfo).
- Long paths: [Go](https://go.googlesource.com/go/+/HEAD/src/os/path_windows.go),
  [Rust](https://github.com/rust-lang/rust/pull/89174).
- Crashes: [Go](https://golang.org/issue/42233),
  [Cargo's release profile](https://doc.rust-lang.org/cargo/reference/profiles.html),
  [Zig](https://www.mintlify.com/ziglang/zig/compiler/debugging).
- DLLs and object files: [D's manifest](https://github.com/D-Programming-Language/dub/wiki/Cookbook),
  [C3's](https://c3-lang.org/build-your-project/project-config/),
  [a DLL not found in Rust](https://users.rust-lang.org/t/cargo-rustc-link-search-not-work-as-i-want-dll-not-found/60146),
  [where Windows looks](https://learn.microsoft.com/en-us/windows/win32/dlls/dynamic-link-library-search-order).
- Build steps: [`go generate`](https://golang.org/issue/20177),
  [Cargo's build scripts](https://internals.rust-lang.org/t/build-security/24166).
