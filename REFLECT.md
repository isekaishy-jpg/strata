# Reflection, Choices and Fixed Values in Strata

A design, worked out with the user on 2026-12-20 and 21, for three things that turned out to be
one: what a choice can do, what is worked out when compiling, and what is left for a type's
description to do when the program runs. It is the redesign of `std.reflect` that TEXT.md and
MAPS.md wait on, and it carries their six requirements.

Strata is an alpha with no users beyond its authors, so this design breaks what it needs to.
Nothing here is built. The measurements were taken on the compiler as it stands.

What the user decided is under "Decisions", and no question is left open. What was settled by
survey and by measuring, and what can wait, are set apart after them.

## What it is for

The aims are TEXT.md's: one way to do a thing; run time and the time to build; power at Strata's
density; easy to guess; the same when compiling as when running. Three more came out of this
work, in the user's words or close to them:

- **Not spread about.** What belongs to the language is in the language, not reached through a
  module of `std`.
- **Mostly automatic.** The compiler does this work unasked, and doing it is required of it, not
  hoped for.
- **Nothing outside a guarantee.** Where a program asks for something to be worked out when
  compiling, it is, or the build fails. Nothing falls back in silence.

**How a choice of how is made.** What is left once a thing is decided, its spelling, its layout,
how the compiler gets there, is not asked of the user. It is surveyed and measured, and settled by
the user's rule of 2026-12-21: **the size of the program counts for less than its speed when it
runs and the speed of the build; and a name or a form is the one a reader, or a model, arriving
from another language would guess.**

## What came before

**A choice,** `type X = | A | B(T)`, is one declaration for what other languages split into an
enum and a tagged union, as Rust's and Swift's `enum` is. One whose variants carry nothing may be
given numbers and the type it is held in (`type Level: u8 = | Debug = 10 | Info`).

**What a choice can do is in three places.** The compiler gives six things to a choice whose
variants carry nothing: `T.count`, `T.from(n)`, `T.parse(s)`, `T.variants()`, `v.name()` and
`v as u8`. `T.variants()` gives a type of `std.iter` and needs `use std.iter`. And `std.reflect`
gives a second way to a count and a name, `type_info(T).variants` and
`reflect.of(&v).variant()`, which works on any choice, by other rules, and slower.

**`std.reflect` describes types when compiling and is read when the program runs.** A
description is read-only data. `fmt` writes any value by walking one; `==` on a record, a tuple,
an array or a choice, and `hash`, walk a type's "plan", a list of steps. The comment in the code
says the optimizer is relied on to fold a plan that is constant and unroll the loop.

**Compile-time evaluation** runs ordinary functions in an interpreter over the compiler's IR,
where a constant is required: a module-level `let`, an array's length, a repeat count, an
argument to a generic that is a value, a module-level `assert`. It refuses three things, found as
it runs: foreign code, a module-level `var`, and an intrinsic with effects.

What is wrong with it, each measured ("What was checked"):

- **`parse` and `name` fit no real key.** They go by a variant's name exactly as written. Of 166
  places that turn a text into a variant or back by hand, none uses that spelling, and `parse` is
  used nowhere.
- **Generic code cannot reach the six.** `T.count` and `T.from` are refused through a type
  parameter, so a library falls back on reflection.
- **`==` has a cliff.** A record of plain numbers is compared where it stands. Give it a field
  that is a choice and the same `==` becomes a call into an interpreter of 238 instructions, and
  nothing in the source shows it.
- **Reflection is slow where it need not be.** Asking a description which variant a value is
  searches the list: 3.8 ns for four variants, 32 ns for a hundred, where the compiler's own
  `name()` is 1.7 ns for either.
- **Every module-level constant is worked out, used or not.** A table in `std.num` costs every
  program that prints 13 ms of a build (PERFORMANCE.md, 62).
- **Nothing inside a function can ask for compile time,** and generic code has nowhere to keep a
  table for each type.

## The design

### Three parts

1. **The language, done by the compiler itself.** A choice's abilities, `==` and `hash` for each
   type, and `match`, with its tables for text. No interpreter is involved, when compiling or
   when running, and each is free until used.
2. **Fixed values.** What a program wants worked out ahead, a constant or a table: worked out
   when compiling by ordinary code, once, and only if used.
3. **Descriptions at run time.** Left with one job, handling a value whose type is not known
   where the code is written, which is printing; and kept to what costs one lookup.

### A choice is finished, not replaced

One `type` stays, for both kinds. No second declaration and no new word for it. What changes is
that its abilities are the language's, the same everywhere, and nowhere else:

- **Walking is in the language:** `loop l in Level { }`, as Odin has it. `std.iter`'s `Variants`
  goes.
- **Every ability is reached through a type parameter,** so generic code needs no reflection for
  these.
- **Each is there wherever it has a meaning.** A count and a variant's name have one for any
  choice. Making a variant from a number or from text has one only where no variant carries a
  value, and stays refused elsewhere, as do numbers given to variants.
- **`std.reflect` is not a second way.** For a choice it reads the same tables the language
  uses, and finds a value's variant by its place, not by searching.
- **Numbers given to variants, and the cast to a number, stay** in the declaration: they are the
  type's layout.
- **A variant may be given its text,** the way it is spelled outside the program, where it is
  declared:

  ```strata
  type Level = | Debug = "debug" | Info = "info" | Warn = "warn" | Error = "error"
  type Code: u8 = | Ok = (0, "ok") | Busy = (16, "busy")     // a number and a text

  Level.parse("warn")      // Level.Warn: found in a table the compiler builds
  l.text()                 // "warn": one lookup
  l.name()                 // "Warn": the name as written, as now
  fmt.println("{}", l)     // Level.Warn: as every value prints, the way it is written
  ```

  One place holds the spelling for both ways, text to variant and variant to text, so the two
  cannot drift apart as two lists written by hand can. A variant given no text has its name as
  written for one. Two variants given the same text are refused where they are declared. Like
  every ability it is free until used, and `parse` stays for choices no variant of which carries
  a value.

### Fixed values, and `$`

One idea: **a fixed value is worked out when compiling, once, only if something uses it, and
kept in memory that is only read.** It is written in two ways that mean the same:

```strata
let TABLE: [8]Row = make()          // at module level, as today

fn lookup[T](x: T) -> str {
    let names = $names_of[T]()      // where it is used; one for each T
    ...
}
```

**`$` means affix:** work this out when compiling and fix the result into the program, a table or
a single value. It means what a module-level `let` with that initializer means, written at the
place of use. In a generic function it is one result for each set of type arguments, which a
module cannot hold. Rust's `const { }` is the same thing and is defined the same way.

What is promised of every fixed value, however written:

1. **It is done when compiling, or the build fails** and names the chain of calls that led to
   the refusal.
2. **Its result is what running the code would give** in a `--debug` build: the interpreter has
   the checks on always, so a sum that overflows is an error there where an ordinary run would
   go on.
3. **There is one copy, at one address, in memory that is only read.** Writing it through a view
   stops the program (TEXT.md, decision 18).
4. **It is worked out only if it is used.**

One restriction, which is the three refusals there are today: no foreign code, no module-level
`var`, no intrinsic with effects. It may depend only on what is known when compiling: literals,
other fixed values, type parameters. And with no heap when compiling, its result is of a size
known beforehand.

### What the compiler does unasked

Most of this work needs no mark. The compiler works out what it can when compiling, and for the
built-in operations doing so is required of it: `==`, `hash`, a variant's name, `from`, `count`
and `match` are written out for the type or are one lookup, and are not left to an interpreter
when the program runs. Where the compiler falls short of that today, as it does for a record
holding a choice, that is a fault to mend and not a choice to make.

What the optimizer folds beyond that is a gain in speed and no part of the language: it never
changes what a program means.

### Descriptions when the program runs

`type_info(T)` and `Any` stay, for code that must handle a value of a type it does not know:
`fmt` writing any value is that. Code that reads a description runs when the program runs, unless
it is a fixed value, when it is worked out when compiling. So a library that wants a table from a
type's description asks for it with `$` and pays once.

### How patterns sit on it

Pattern matching, designed since in PATTERNS.md, is built on the first two parts and adds no
third thing:

- A test for a variant, a constant, a range: the compiler's own work.
- A pattern that is text needs a table, measured at about 6 ns a lookup (TEXT.md). The compiler
  builds it directly, since through the interpreter it would cost every build.
- `parse` stops being a mechanism of its own. It is the same table a `match` on text gets, made
  from the texts the variants were given.
- A named constant used as a pattern is a fixed value.

### What it is not

- **Not code written for each field.** A library cannot loop over a type's fields with each
  field's own type, as Zig's can and as Rust's `serde` does by macro. A serialiser walks the
  description when the program runs, as Go's `encoding/json` does, or is written by hand for a
  type that matters. This is the main thing given up, and can be added later with nothing here
  broken.
- **No type is made, and no syntax added,** when compiling. There is no second language for it.
- **No `var` is read when compiling.** Reading one "as first given" was looked at and shelved.

## What it keeps true for TEXT.md and MAPS.md

Their six requirements, and how each is met:

1. *A description tells text from bytes.* `str` is its own type (TEXT.md); its description says
   so.
2. *Text is compared one way.* The compiler writes `==`; there is no second path through a plan.
3. *Text is hashed as it is compared.* The compiler writes both from the same walk of the type.
4. *For a key of one number, `==` is one comparison and the hash one multiply, in line.* That is
   what "written out for the type" gives.
5. *A hash's top bits are the good ones.* Kept.
6. *Nothing outside the module that hashes and `std.map` depends on which hash it is.* Kept (the
   module is `std.hash`: "Settled by survey and by the rule"), and the keyed
   hash MAPS.md asks for is written by the compiler beside the quick one.

## What must change

None of it is begun. Roughly from smaller to larger, by estimate and not by measurement:

- **A choice finished** (`src/parser.rs`, `src/sema.rs`, `std/iter.str`): `loop` over a choice;
  the abilities through a type parameter; a count and a name on every choice; a text given to a
  variant, read back and parsed by; `std.iter.Variants` gone.
- **Fixed values worked out only when used** (`src/comptime/`): with care for constants that
  depend on each other. `strata check` and the tests go on working out every one, so that a
  constant that fails is still found when nothing uses it.
- **`$`** (`src/parser.rs`, `src/sema.rs`): the mark, its checking, and one result for each set
  of type arguments.
- **Results kept between builds.** The key holds the code, what it calls, its inputs, the
  compiler's version and the kind of build. A first build and a later one must give the same
  program, which is tested.
- **`==` and `hash` written for every type** (`src/ir.rs`, `std/reflect.str`): the plan's
  interpreter no longer reached when the program runs.
- **`std.reflect`** keeps `type_info`, `Any` and what `fmt` needs; finds a variant by its place;
  loses `eq`, which `==` on a value of a generic type already is, and `hash`, which moves to
  `std.hash`.
- **Tables for a `match` on text,** with the pattern work.
- **The tools:** the editor's server, the fuzzers that compare builds, and `rails`, each learning
  `$` and that a constant may go unworked.
- **The kits and programs, brought into line** as work and not as a question: a conversion
  between a text and a variant written by hand becomes a text given to the variant, and
  `T.variants()` becomes `loop v in T`.
- **REFERENCE.md and SPEC.md,** where they list what a choice is given and what is worked out
  when compiling.

## Decisions

The user's, on 2026-12-20 and 21.

1. **One `type` for both kinds of choice.** No second declaration and no keyword for the kind
   whose variants carry nothing. A split, as Odin and C3 have, was looked at at length and adds
   the most for what it gives: the abilities are free until used, so a word to gate them saves
   nothing.
2. **A choice's abilities belong to the language,** the same everywhere, and are not reached
   through `std`. A single door built into the compiler with library code over it was turned
   down for pushing the rest into `std`.
3. **`==` stays automatic,** as TEXT.md decided. Nothing here changes what was gone over there.
4. **Reflection when the program runs is kept to where it is free or nearly so:** one lookup.
5. **Compile-time work is mostly automatic, and the optimizer doing it is required,** not hoped
   for.
6. **`$` means affix:** it fixes a result into the program when compiling, a table or a value,
   and the build fails if that cannot be done.
7. **Nothing is allowed outside a guarantee.**
8. **Reading a `var` when compiling is shelved.** It would be the `var` as first given, which a
   module-level `var` has when compiling and a local has not.
9. **`$` also helps with the cost of building:** a fixed value is worked out only if used, and
   its result may be kept between builds, which the restriction makes safe.
10. **A serialiser is left to the description at run time** for now, as Go does it.
11. **A variant's outside spelling is a text given to it where it is declared,** as C3 and Swift
    have it, and `parse` and reading it back both go by that text. Chosen over adding nothing
    and writing the spellings as the arms of a `match`, which says each one twice, once for each
    way; and over a rule of case for a whole choice, which does not reach a spelling that is no
    respelling of the name. Of the 166 places that do this by hand, none uses the name as
    written.

## Still to decide

Nothing. The one question that stood here, how a variant is spelled outside the program, is
decision 11.

## Left for later

Not open questions: none is needed for the design to stand, and none is closed off by it.

- **Compiled code run during the build** in place of the interpreter. Measured at eighty times
  faster for one real table, and the largest piece of work. Not needed once a value is worked
  out only when used and then kept.
- **A heap when compiling,** for a result whose size is not known beforehand.
- **A size in a generic type that is an expression,** `Seen[T, type_info(T).variants.len]`,
  which the parser refuses today.
- **Typed loops over a type's fields,** the step that would give a serialiser its speed
  (decision 10 leaves it out for now).

## Settled by survey and by the rule

Choices of how, not of what, each settled by what was read or measured and by the rule under
"What it is for". None was asked of the user.

- **A variant given a number and a text is written with both in a tuple,** `= (16, "busy")`, and
  with either alone as `= 16` or `= "busy"`. Nim writes it so, and Python's enums take a tuple
  for a value; Strata has the tuple already.
- **The text is read back with `text()`, and found with `parse`.** These are Strata's own words:
  its code declares `parse` 31 times and calls `.text()` 227 times, and TEXT.md calls a `str`
  text throughout. Rust's habit is `as_str()`, which Strata uses for a builder's contents.
- **`{}` prints a choice by its name, `Level.Warn`, whether or not it was given a text,** and
  the text is asked for: `l.text()`. `{}` prints every value the way it is written in the
  source today (`Conf { name: "db", level: Level.Warn, port: 5432 }`, tried), and stays one
  rule so. Printing the text would make what is printed turn on how the type was declared, and
  would want a second rule for a choice inside a record. The way out and the way back are both
  named, `text()` and `parse`. Swift, C# and Java print the name; Nim prints the text given
  (from what is known of them, not read afresh). Put to the user on 2026-12-21, and taken.
- **`$` is a mark before an expression,** binding as tightly as a call, as C3 marks what is done
  when compiling. A module-level `let` needs none, being a fixed value already.
- **`==` and `hash` are written once for each shape of type, not once for each type.** Two types
  whose plans are the same share one function, as Go shares its comparison of 8, 16 or 32 plain
  bytes among every type of that size. That is the speed of written-out code without a copy for
  each type, so the rule's lesser thing, size, is kept as well.
- **`parse`, and a `match` on text, are a perfect hash.** Measured in TEXT.md at 6.2 ns a lookup
  against 19.2 for the tree of tests the compiler makes for `parse` today, which is also 8 KB of
  code for a hundred variants.
- **Generic code compares with `==` and hashes with `hash.of`.** `==` on a value whose type is a
  type parameter works today (tried, in a function over `[]T`), so nothing need call a
  comparison by name. A hash has no operator, so it keeps a name: `hash.of[T](a)` in `std.hash`,
  with its keyed form beside it, where a reader looks for a hash and where Zig keeps its
  `autoHash`. `reflect.of` is the habit the name follows.
- **A variant's name and text are slices in a table indexed by its place:** 1.7 ns, measured,
  the same at four variants and at a hundred.
- **The reference says of each built-in operation that it is never interpreted** when the
  program runs, as decision 5 requires and as Strata's rule has it that what is guaranteed is
  said where the thing is described.

## Surveyed and measured: keeping results, and the interpreter's speed

Both were surveyed and benched on 2026-12-21. Everything here is benched again as it is built.

**Keeping results between builds.**

- Go keys a build's result by a hash of everything that went into it: the command, the contents
  of every file read, and which compiler (its version in a release). Zig hashes a list of its
  inputs the same way, and says on a miss which file changed. Strata's build already records
  each file it read with the hash of its contents, so the key is half made.
- Measured here, for a result the size of `std.num`'s table (10,688 bytes): opened and read in
  65 to 70 microseconds, hashed in 21, written and put in place in 0.75 ms. A result found is
  therefore about a tenth of a millisecond, where working it out takes 13.2 ms: more than a
  hundred times less, and less than running it as compiled code.
- So: keyed by the contents of the files its code is in, its inputs, the compiler's version and
  the kind of build; written to a new file and put in place whole, so that two builds at once
  cannot leave half of one. Keying by file is coarser than by function and is right far more
  often than it is wrong; finer is to be benched before it is built. `strata check` and the
  tests work every result out again and compare, which is what finds a stale one.

**The interpreter's speed.**

- **The interpreter is not slow; what it is given is.** It takes about 3.4 ns a step, which is
  quick for an interpreter. But one turn of a loop whose body is six operations is about 50
  steps, counted by where the limit of 100,000,000 falls (near 2,000,000 turns). The code it
  runs is lowered as a `--debug` build's is and not optimized: every local is read and written
  through memory, a position is noted for each statement, a constant is made again each time,
  and a multiply is checked for overflow by a division.
- **So the gain is in leaner code for it, which is optimization,** and not in a new interpreter:
  locals kept in registers and constants folded, with the checks left in. From 50 steps a turn
  toward 10 or 15 would bring it near what the best interpreters reach, about 12 times slower
  than compiled code (wasm3's own figure, and a study's rule of thumb of 10). Not measured: it
  cannot be until it is built.
- **Compiled code is faster still, and only inside the compiler.** The same table takes 0.16 ms
  as compiled code and 0.33 ms with a `--debug` build's checks, which are the interpreter's own.
  But starting a program here costs 6.5 to 7.4 ms before it does anything, so a helper program
  run for each value would be slower than a good interpreter. It pays only if the compiler runs
  the code in its own memory, which is the large piece of work, and is left last.
- **The optimizer works out small calls already.** `spin(1000)` in ordinary code is a constant
  in the built program; `spin(5000)` is a loop left to run. That is the automatic path, and its
  limit cannot be seen in the source: a `$` is what says which is meant.

By the rule, in the order they repay: work a value out only when it is used; keep its result;
give the interpreter leaner code; and last, run compiled code inside the compiler.

## What it costs

- **To the language:** one mark.
- **To a build:** the interpreter's time for a fixed value, once, and nothing if its result is
  kept. A program that does not use it pays nothing.
- **To a running program:** nothing. A fixed value is data, and a lookup about 2 ns.
- **Errors are found later.** A constant that fails is reported today though nothing uses it.
  Working out only what is used hides it, so `strata check` and the tests must still work out
  all.
- **More code for `==` and `hash`:** one comparison written for each type compared, where one
  interpreter served all.
- **One table for each type** a generic function with a `$` is used with.
- **Kept results are new state,** which can be stale, and a stale one is wrong in silence.
- **Nothing can be printed while a value is worked out,** printing being foreign code. A function
  that builds a table is tried as ordinary code first.
- **A fixed value cannot hold the address of a description,** as REFERENCE.md already says.

## What was checked

All on the compiler of 2026-12-20 and 21. Times are the least of several runs.

**How a choice's abilities are used,** over `std`, the kits, the examples and the tests, and
Strata3D2:

| | By hand | By what the compiler gives |
| --- | --- | --- |
| A text to a variant | 33 | 0 |
| A variant to a text | 133 | 17 |

In none of the 166 is the text the variant's name as written. Text to variant: 66% the name in
another case, 21% the name in another case with `_`, the rest shortenings (`"hp"` for
`Highpass`). Variant to text: about half the name respelled (`"DEBUG"`, `"grand_piano"`), most of
the rest messages for an error. The six calls of `.parse(` on a type's name are other types' own
functions (`Wav.parse`, `DnsResponse.parse`).

**Where the abilities stand today:**

| | Needs an import | Through a type parameter | On a choice that carries values |
| --- | --- | --- | --- |
| `T.count` | no | refused | refused |
| `T.from(n)` | no | refused | refused |
| `v.name()` | no | works | refused |
| `v as u8` | no | | refused |
| `T.variants()` | `std.iter` | refused | refused |
| `loop v in T` | | | refused for any type |
| a name and a count through `std.reflect` | no | works | works |

**Who reads a description:** `type_info` is called 9 times outside `std/reflect.str`, all in
`std` (`fmt`, `math`, `num`). No kit and nothing in Strata3D2 reads one.

**`==`, disassembled.** A record of two numbers: compared where it stands. A record of 96 bytes
of numbers: one call to a comparison of bytes. A record of a number and a choice: a function of
92 instructions that calls the plan's interpreter (238 instructions) twice.

**What reflection adds to a build,** against a program that does nothing (14.1 ms):

| | Added | To the program |
| --- | --- | --- |
| `==` on a record of two numbers | 0.2 ms | nothing |
| `T.count` and `T.from` | 0.3 ms | nothing |
| a variant's `name()` | 1.0 ms | nothing |
| `T.parse` | 1.8 ms | nothing |
| `type_info(T)` read once | 2.7 ms | nothing |
| `==` on a record holding a choice | 11.2 ms | 3 KB |
| `use std.io` alone | 42.5 ms | nothing |
| `std.fmt`, one `println` | 108.6 ms | 31 KB |

Declaring a choice of a hundred variants adds nothing; its names 3.5 KB; its `parse` 8 KB.

**Reflection when the program runs,** nanoseconds a call:

| | 4 variants | 100 variants |
| --- | --- | --- |
| a variant from its number | 1.7 | 2.6 |
| a variant's name, built in | 1.7 | 1.7 |
| the same, through the description | 3.8 | 32 |
| `parse`, built in | 3.7 | 3.9 |

**What compile-time evaluation does today:**

- A table of records, a text taken from a description, and a table of a choice's names, each as
  a module-level `let`: work.
- An array's length read from `type_info(T)` inside a generic function: works.
- A count written over a description in library code: folded to a constant, with no call.
- The heap (a `Vec`): refused, "it reads `heap`, a `var`, which may change".
- A size in a generic type that is an expression: refused by the parser.
- A `let` inside a function, from a call: worked out by the optimizer when the work is small (a
  loop of 1,000 turns was, one of 5,000 was not), with nothing in the source to say which.
- A local, `let` or `var`, where a fixed size is required: refused, the name not being seen.
- A module-level `var` first given by a call: worked out when compiling. A constant that reads
  it: refused. So its first value is there to be had, which is what was shelved.
- A sum that overflows: runs in an ordinary build, and is an error when compiling.
- Printing when compiling: refused, foreign code.
- A constant with a false `assert` that nothing uses: reported.

**How fast the interpreter is.** A loop of 100,000 turns adds 17.5 ms to a build and one of a
million 171 ms: about 170 ns a turn, some 170 times what the same loop takes run. Ten million
turns pass the limit of 100,000,000 steps.

**One real table,** `std.num`'s powers of five: 13.2 ms worked out by the interpreter when
compiling, on every build; 0.16 ms for the same function run as compiled code, and 0.33 ms as
compiled code with a `--debug` build's checks.

**What the alternatives cost on this machine.** Starting a program that does nothing: 6.5 ms at
the least, 7.4 in the middle of forty. A file of 10,688 bytes opened and read: 65 to 70
microseconds; written and put in place: 0.74 to 0.79 ms; hashed: 21 microseconds.

**The interpreter, step by step.** The limit of 100,000,000 steps is reached between 1,984,375
and 2,054,687 turns of the loop timed above, so a turn is about 50 steps and a step about 3.4 ns.
The function as a `--debug` build lowers it is 93 instructions in 13 blocks: 21 that make a
constant, 15 operations, 9 positions, 8 addresses of a local with 5 loads and 5 stores, and a
division to check one multiply.

## Sources

How other languages do each part.

**One construct or two, and where abilities come from.**

- Read in full: C3's "Enums" (<https://c3-lang.org/language-common/enums/>: an enum apart from
  its union; `names`, `values`, `from_ordinal` on every enum; values attached to each variant at
  the declaration, and a lookup by one). Odin's overview
  (<https://odin-lang.org/docs/overview/>: an enum apart from a union; `for d in Direction`;
  an array indexed by an enum).
- As summaries of searches: Go's compiler writing an equality and a hash for each type
  (<https://go.dev/src/cmd/compile/internal/reflectdata/alg.go>); Swift's SE-0185
  (<https://github.com/swiftlang/swift-evolution/blob/main/proposals/0185-synthesize-equatable-hashable.md>);
  Nim's `parseEnum` walking every value, and one report of it taking 60% of a program's time
  (<https://www.mail-archive.com/nim-general@thregr.org/msg00828.html>); Ada's attributes of an
  enumeration and its pragma to drop their tables
  (<https://www.adaic.org/resources/add_content/standards/12rm/html/RM-3-5-5.html>).
- As a summary of a search: Nim's manual on an enum's fields, each given a number, a text, or both
  in a tuple (<https://nim-lang.github.io/nimony-website/language.html>).
- From memory: Rust, Haskell's `deriving`, Zig, Java, and Python's enums.

**Working things out when compiling.**

- Read in full: C3's "The downsides of compile time evaluation"
  (<https://c3-lang.org/blog/the-downsides-of-compile-time-evaluation/>: code mixed with code for
  compile time is hard to read and to change by tool; so mark it, make no types with it, and
  extend no syntax) and its "Compile Time Evaluation"
  (<https://c3-lang.org/generic-programming/compiletime/>). The Rust Reference on const blocks
  (<https://doc.rust-lang.org/reference/expressions/block-expr.html>: a const block may use the
  generic parameters in scope and is a constant item with them in scope; it is worked out if its
  code is ever run, and may not be if it is not).
- Read in part: D's "The New CTFE Engine"
  (<https://blog.dlang.org/archive/2017/04/10/the-new-ctfe-engine/>: an interpreter over the
  syntax tree ran out of memory on a loop to ten million; a function is worked out when compiling
  only if it needs to be).
- As summaries of searches: Zig's quota of 1,000 backward branches, raised to 2,000,000 in its
  own formatting code (<https://ziggit.dev/t/what-is-the-eval-branch-quota/7852>), and its
  `comptime` as a guarantee; Rust's lint after 2,000,000 steps; C++'s `constexpr`, `consteval`
  and `constinit`; D's `enum` copied to each use against `static immutable` with one place; Jai's
  `#run`.
- From memory: that Rust's `serde` generates code for each type by macro, and that Go's
  `encoding/json` reads a description as it runs.

**Keeping results, and how fast an interpreter can be.** As summaries of searches: Go's build
cache, keyed by a hash of a result's whole description
(<https://go.dev/src/cmd/go/internal/work/buildid.go>, <https://pkg.go.dev/cmd/go/internal/cache>);
Zig's cache of hashed inputs (<https://www.ratfactor.com/zig/stdlib-browseable2/Build/Cache.zig.html>);
wasm3's own figures, about 12 times slower than compiled code and 4 to 5 than a JIT
(<https://github.com/pannous/wasm3>), and a study finding the rule of ten times roughly so
(<https://arxiv.org/pdf/2205.01183>). Not confirmed: whether Rust keeps on disk what it works out
when compiling; its source could not be read.
