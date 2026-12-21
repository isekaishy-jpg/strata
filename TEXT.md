# Text in Strata: the Core

A design, written with the user on 2026-12-20, for what text is in the language: its type, what
`==` means on it, and how it meets bytes. It began as a look at pattern matching, which turned out
to need text settled first.

It began as the core only. Three pieces of work followed it, and each is designed since:

- **The library side** of text (`std`'s signatures, ordering, building, encodings), in this
  document under "The library side".
- **`std.reflect`'s redesign,** which carries out what this document says comparison means. It
  is designed since, in REFLECT.md.
- **Pattern matching,** designed after, on top of this. It is designed since, in PATTERNS.md.

Strata is an alpha with no users beyond its authors, so this design breaks what it needs to.
Nothing here is built. The measurements were taken with hand-written Strata on the compiler as it
stands, and say what a compiler change should reach, not what one has reached.

## What it is for

The aims the user set while it was worked out, not ranked against each other:

- **One way to do a thing,** and no pile of special cases. A rule Strata already has is better
  than a new one.
- **Run time, and the time to build.**
- **Power, at Strata's density.** No extra words at each use.
- **Easy to guess.** Strata borrows what established languages agree on; a reader, or a model,
  arriving from another language should guess right.
- **The same when compiling as when running.**

## What came before

`str` is another name for `[]u8`. The checker cannot tell them apart, and each feature that
touches text has had to pick one meaning for both:

- `==` refuses a `str`, with a message of its own (`use str.eq`), yet compares a `str` inside a
  record or a tuple by its contents.
- `std.reflect` says a description cannot tell `str` from `[]u8`, and that "binary data that
  should not be read as text is a distinct type". That type is `mem.Bytes`, and `std.fmt` tests
  for it by name in two places so that it is not written as quoted text.
- A function declared to take `[]u8` is reported in errors as taking `str`.
- `std` holds two loops that compare bytes: a private one in `std.reflect`, which compares a
  `str` inside a record, and `str.eq`, which compares one that stands alone.
- `Kind.parse` takes only a variant's exact spelling, so text from outside a program rarely fits
  it.

What the code does about it, counted over `std`, `kit`, `examples`, `tests` and `rails/std` by
scripts that read the text and not the types, so the numbers are near and not exact:

| Count | What |
| --- | --- |
| 1,654 | calls of an `eq` function on text; 1,062 of them against a literal |
| 71 | runs of three or more such tests on one value, 521 tests in all, the longest 119 |
| 33 | separate copies of a `same_text` helper, called 170 times |
| 240 | `assert(eq(...))`, which shows no values when it fails, as only an operator's operands are shown |
| 0 | uses of `Kind.parse` on a choice |
| 1,455 and 401 | parameters and results declared `str`, and declared `[]u8`, outside the Windows bindings |
| 15,893 | text literals; 237 hold a byte that is not ASCII or a `\x` escape |
| 13 | calls into `std.utf8`; none of the grapheme kit |

Of the literals compared, 34% are four bytes or fewer, 72% eight or fewer, and 94% sixteen or
fewer. Text in Strata's code is short, mostly ASCII, and compared by its bytes.

The cost shows at run time. A chain of 106 `str.eq` tests takes 157 ns a key; the same chain in C,
where the compiler writes each comparison of a known length where it stands, takes 29 ns.

In 2026-12-15's review (ROADMAP.md, "Wave 56 planned again") string patterns were turned down as
duplicating `Kind.parse` and `match`. That reasoning holds on paper. In the code the thing they
would duplicate is not used.

## The design

### One text, or a row of bytes

Strata's pointers have this rule: a pointer is to one thing, unless it says it is into a row, and
only the checker tells the two apart. Text takes the same rule.

**A `str` is one text. A `[]u8` is a row of bytes.**

| | One text | A row of bytes |
| --- | --- | --- |
| Its type | `str` | `[]u8`, and `^u8` with no length |
| Made by | `"..."`, `b as str` | `^s[a..b]`, `^s[i]` |
| Taken whole | `==`, `!=`, written as text | not compared whole |
| Taken by item | `s[i]`, `s[a..b]`, `s.len` | `b[i]`, `b[a..b]`, `b.len` |

Both are a pointer and a length, and a program is the same code whichever it says.

Text is one case of something wider, which the language has the means for already:

**A slice is a view. A type made from a slice with `distinct` is a run taken as one value.**

```strata
type Seq[T] = distinct []T        // once, in std.mem

type Kids = distinct []Ty         // names `Ty` behind a slice, which may come later
type Ty =
    | Int
    | Bool
    | Tuple(Kids)                 // the branches are part of the value
    | Func(Kids)
```

Declaring the type is the writer saying that the run is a value. Such a type is compared and
hashed by its contents, to any depth, and so may be a map's key; a piece of it is of the same
type; a loop walks its items; `as` turns a slice into it and `^x[a..b]` gives the row of it. It
owns nothing: it is still a pointer and a length, with a slice's lifetime. A `str` is the one of
these the language gives, for bytes, with literals and its meaning as text added.

### The type

- `str` is a type of its own. It is not `[]u8`, and neither is accepted where the other is wanted.
- Its layout is a slice's: a `^u8` and a length, sixteen bytes. `s.len` counts bytes.
- Its items are bytes. `s[i]` is a `u8`. A dot and brackets on a `str` act on its bytes, as they
  act on the array a `*[N]T` points to.
- It makes no promise about what the bytes are. Text is expected to be UTF-8 and is not checked;
  `std.utf8` says whether it is, for the code that needs to know.
- It owns nothing. It is a view, as a slice is, and the escape check follows it as it follows one.

### Literals

A literal takes the type it is given, as a number does. `"abc"` is a `str` where a `str` is wanted
and a `[]u8` where bytes are wanted, so passing a literal to a function that takes bytes needs
nothing written. With nothing to say which, it is a `str`.

A literal may hold any bytes, through `\xHH`. `'a'` stays a `u8`.

**A literal's bytes are not to be written.** They are kept with the program's constants, where a
write stops the program, in every build, and the compiler running code itself refuses one
("writes to a constant"). A literal still takes the type it is given, `[]u8` among them: a
function that fills the bytes it is given, handed `"hello"`, stops there and says why
(decision 18).

**A literal is followed by a zero byte that its length does not count.** Its row, `"name".ptr` or
`^"name"[0]`, is therefore C's text as it stands, and no literal needs `\0` written at its end.
This is so of a whole literal only. A piece of one is followed by the literal's next byte, and a
text made when the program runs is followed by a zero only where the function that made it says
so in its comment.

### Equality

**Two texts are equal when they have the same length and the same bytes.**

That holds whether the text stands alone or sits inside a record, a tuple, an array or a choice;
at run time and when compiling; and wherever its bytes are stored. Equal texts hash alike.

- `==` and `!=` are the way to compare text. There is no other.
- A `str` is read and not written: assigning to a byte of one, or taking a byte's address, is
  refused (decision 18). Its bytes, to write, are had with `^`.
- Nothing is folded, ordered or normalised: upper and lower case differ, and two spellings of one
  accented letter differ.
- A `str` and a `[]u8` are not compared with each other. One is converted first.
- A slice is not compared, and neither is a record, a tuple or an array that holds one
  (decision 16).
- A `distinct` type made from a slice is compared only where its items are. One whose items hold
  an interface, or a slice, is refused as they are (so the compiler has it today).
- A run that holds itself is not a value. Comparing one does not end: it goes round until the
  stack is gone and the program stops, saying so (tried). Nothing looks for it beforehand, as
  nothing does in Rust, and a pointer is the way to name a thing that names itself back, since a
  pointer is compared by its address.
- Against a literal the compiler knows the length, and writes the length's test and one or two
  compares of whole words where the `==` stands. Two texts of lengths known only at run time are
  compared by one loop over words.

Ordering (`<`, and keys to sort by) is not part of this document.

### A piece of a text

`s[a..b]` is a `str`. A piece of a text is a text. (A piece of an array is a slice, because the
array's length is part of its type; a text has no such length to lose.)

### Between text and bytes

Neither becomes the other by itself.

```strata
let s: str = "hello"

s[1..3]      // "el": a str
^s[1..3]     // those two bytes as a row with a length: []u8
^s[..]       // all of its bytes: []u8
^s[1]        // the row from the second byte, with no end: ^u8

let b: []u8 = ^s[..]
let t: str = b as str     // bytes said to be a text
```

- **Text to bytes is `^`,** which already means "as a row". `^s[i]` works today. `^s[a..b]` is
  new: today `^` takes an item and not a range.
- **Bytes to text is `as str`.** It is a claim about the bytes, so it is written.
- On a `[]T`, `a[lo..hi]` is already a row with a length. `^a[lo..hi]` would say the same thing
  twice and stays refused, as `p.*.x` is refused where `p.x` does the same.

### Comparing bytes

`==` does not compare a slice. A slice is a row, a view into something else, and how long the
comparison takes is known only at run time: it is a call a reader can see. This is the rule Strata
has today for every `[]T`, and it stops being an exception made for text.

Bytes are compared in one of three ways, all of which run today:

```strata
// Eight bytes as one number.
(^a[0] as ^u64)[0] == (^b[0] as ^u64)[0]

// A length known when compiling: the bytes seen as one array, which `==` compares.
(&a[0] as *[32]u8).* == (&b[0] as *[32]u8).*

// A length known only at run time: a loop over words, then the last few bytes.
```

The first two read a fixed number of bytes through a row, which is not checked: the caller knows
the buffers are that long. The third is one loop, written once in `std`. It is the same loop `==`
uses for two texts, and there is only the one.

### Part of a text as something else

A row read as wider items lets a part of a text, or of any bytes, be taken as a number or a record
with no copy. Both run today, and the first also when compiling:

```strata
fn tag(s: str) -> u32 {
    return (^s[0] as ^u32)[0]
}

let RIFF: u32 = tag("RIFF")          // worked out when compiling

type Header = packed { magic: u32, version: u8, kind: u8, size: u16 }
let h = &data[0] as *Header          // the first eight bytes as a record
```

This is what makes a comparison against a literal one compare of a number, and it is how a format
laid out in bytes is read without a pattern syntax of its own.

### When compiling

Everything here means the same when worked out while compiling. A comparison against a literal,
`Kind.parse`, and a lookup written with reads of words through rows were each run inside a
compile-time `assert`, and a false one failed as it should.

### What text is not

- **Not checked UTF-8.** A promise would need a check at every conversion, could not survive a
  slice that cuts a character, and could not hold a file's name or an environment variable that
  is not valid.
- **Not a sequence of characters.** Code points are `std.utf8`'s; nothing decodes behind an index
  or a loop.
- **Not an owner.** Building and keeping text is the library's.
- **Not joined or repeated by an operator.**
- **Not converted silently,** in either direction.

### What pattern matching may rely on

For the design that follows, and not designed here (it is PATTERNS.md):

- A `str` is compared by `==`, so wherever that design lets a constant stand as a pattern, a text
  literal can.
- A `str` has items, so a pattern over items applies to it, an item being a `u8`.
- Either meaning is exact bytes, by the rule above.

### What `std.reflect`'s redesign must keep true

This document says what comparison means and not how it is carried out. Whatever carries it out:

1. **Tells text from bytes** in a type's description, so that `mem.Bytes` and the tests for it in
   `std.fmt` are not needed, and a `[]u8` is written as numbers.
2. **Compares text one way,** alone or inside another value.
3. **Hashes text as it compares it.**

## What must change

Not measured, and none of it begun. The work on pointers (ROADMAP.md, M387) touches the same
files, and this follows it.

- **The compiler.** For every `distinct` type made from a slice, of which `str` becomes one: `==`
  and `!=` on it, written out where a literal is one side; a piece of it keeping its type; `^`
  before a range of it; a loop over it; errors that
  name each type as it is written. The checker tests for `str` by hand in 28 places today.
- **The compiler when it runs a program's code itself.** A literal there has no zero after it:
  reading the byte past one is refused as "outside any value" (tried), where the program as
  built has the zero. Decision 15 promises the zero, and the design promises the same when
  compiling as when running, so the interpreter's literals get one (`src/comptime/interp.rs`).
- **For decision 18.** The checker refuses an assignment to a byte of a `str` and the address
  of one. `--debug` builds keep a copy of a `let`, or a parameter, whose address, row or slice is
  taken, and compare it when its scope ends. A write to a constant when the program runs says
  that it was one, as the compiler says it already when it runs the code itself: Windows gives
  the fault as a write, and where. REFERENCE.md says that `let` holds for the name and not for
  what is reached from it. The map's own check is in MAPS.md.
- **Every writer gains `write_some`,** the interface's one method, beside the `write_str` it has:
  `ByteBuf`, `fmt.StringBuilder`, `io.Buffered`, a `File`, a `Socket`. `ByteBuf.write`, which
  gives nothing back, and the `File.write` that STD_NET_FILES.md plans, which writes all or
  fails, are untouched: the interface's method was first to be called `write`, which neither
  could have been.
- **The optimizer and the emitter,** for the loops this design leans on. Four changes, found in
  the code Strata makes for them and looked up in how other compilers do the same ("What was
  checked", below). Each is held to what is known to be safe:
  1. **A constant too wide for an instruction to hold is made once before a loop,** not on each
     pass. The emitter already keeps such a constant in a register when it has one and makes it
     again when it has not; what is missing is moving where it is made out of the loop. 951
     constants of 64 bits stand in function bodies today, most in `std/math.str` and `kit/math`.
  2. **A test of a value against zero is left out after `and`, `or`, `xor` or `andn`,** which
     leave the flags as the test would. Not after an addition, a subtraction or a shift, whose
     flags differ where a `--debug` build's check for overflow reads them.
  3. **`~a & b` is the one instruction `andn`,** which every processor Strata builds for has.
     18 places today.
  4. **A comparison that only decides a branch is not first made a 0 or a 1 and then tested,**
     where `&&` or `||` gives a value, as in `return a == b && c == d`.

  Three more were looked at and left: a rotate written with shifts is four instructions, and is
  written `bits.rotl`, which is one (5 places write it by hand, 28 by name); `x - c` as `x + (-c)`
  for a wide `c` has 7 places and is not the same where overflow is checked; and dividing what
  `ctz` gives has none.

  After any of the four, the fuzzers that compare the builds are run, and rails over the tests,
  as ROADMAP.md asks after a change to the optimizer or the emitter. The first moves the speed of
  the math kernels too, which are being measured now: it lands before those measurements or
  after them, not between.
- **`std`.** `str.eq` goes, and its callers write `==`. `mem.Bytes` goes. The two loops that
  compare bytes become one. Signatures that carry bytes as `str`, such as a file's contents and
  the one method of `io.Writer`, are for the library's design.
- **Kits and programs,** brought into line as `std` is, with nothing of their own to decide: each
  function that takes or gives text or bytes takes the type the rules above give it, as `std`'s
  254 were gone over, and the compiler names each place that no longer builds. Each place bytes
  become text gains an `as str`, and each place text is
  handed to a function of bytes a `^`. How many there are is not known: of 1,133 arguments whose
  type is declared and whose function is unambiguous, 5 pass text where bytes are wanted and none
  the other way, but as many again have types the scripts could not see. Only a compiler that
  counts them will say.
- **What a program prints.** A `[]u8` written through `fmt` becomes numbers where it was quoted
  text, so recorded test output that shows byte slices changes.
- **SPEC.md and REFERENCE.md,** where they say `str` is `[]u8`, and to say that a literal is
  followed by a zero. The Vulkan kit's generator and the nine other literals lose their `\0`.

## Decisions

Taken with the user on 2026-12-20. Those proposed in the work, and not the user's own, were
confirmed by the user the same day.

1. **`str` is its own type: one text, where `[]u8` is a row of bytes.** The user's idea, that
   text follow the pointer rule. Turned down: keeping one type and letting `==` compare every
   slice, which is Zig's model finished, because the compiler would still not know text from bytes
   and formatting, errors and descriptions would stay as they are; and a third name, `text`,
   beside an unchanged `str`, which was weighed when breaking changes were thought a cost and
   dropped when the user said they are not.
2. **The same layout, told apart by the checker alone.** It is the pointer rule's own wording.
3. **No promise of UTF-8.** Turned down: Rust's and Hare's checked text. Strata's code
   calls `std.utf8` 13 times in 678 files, Windows hands back names that need not be valid, and a
   promise costs a check at every conversion.
4. **Its items are bytes.** Turned down: items that are code points or characters. D's
   library decoded behind the programmer's back and its next version does not; Swift's indexing by
   character is linear.
5. **Equal is the same length and the same bytes, alone or inside another value.**
6. **A `str` and a `[]u8` are not compared, and neither becomes the other by itself.** Turned
   down: accepting text where bytes are wanted without a word, as C3's
   `inline` does. Strata turned down silent widening of numbers on 2026-12-15, and the pointer
   rule says neither becomes the other.
7. **Text to bytes is `^s[a..b]`; bytes to text is `as str`.** The user's idea, that `^` say
   it where a cast would. `^` before a range of a plain slice stays refused.
8. **A piece of a text is a text.** Every surveyed language with a text type does this.
9. **A literal takes the type it is given.** It is what a distinct type's literal does
   today.
10. **`==` does not compare a slice.** It is today's rule for every `[]T`, kept. Bytes of
    a size known when compiling are compared as an array or a number; of a size known at run time,
    by one loop.
11. **One loop compares bytes,** and `==` on two texts uses it. `std` has two today.
12. **`str.eq` goes,** and its callers write `==`. A named equality keeps its value in three places, none of them text's own: the loop
    behind `==`, bytes of a length known at run time, and equality that is not plain structure
    (`eq_ignore_case`, a type's own method). Nothing in the code passes `str.eq` as a value.
13. **This document says what `==` means, not what carries it out.** `std.reflect` is to be
    designed again, and takes the three requirements above.
14. **Text first, then the library, then patterns.**
15. **A text literal is followed by a zero byte that its length does not count.** Promised, where
    before it was only so. Turned down: leaving it unsaid, which would save a byte a literal and
    leave the linker free to give a short literal the first bytes of a longer one. It does
    neither today (equal literals share their bytes; one that begins another does not), and the
    byte is a small part of a percent of a program. Zig promises the same. Rust and Go do not,
    having a type of their own for C's text; Strata has none, a row being one, so the zero is
    what makes handing a literal to C right.
16. **What `==` compares, and so what may be a map's key:** numbers, `bool`, pointers by their
    address, a `str` by its contents, and an array, a record, a tuple, a choice or an optional
    made of those. **A slice is not compared, and neither is anything that holds one.** A slice is
    a view, and whether its contents or its place is meant the type does not say; Zig refuses it
    as a key for that reason and Go refuses it too. Strata's types say which in every other case,
    and the ways to say it for bytes are short: `b as str` for their contents, an array seen in
    them where the size is known, the pointer for the place. No type for a view is added, a slice
    being one already. A run of values of any length taken as one value is a `distinct` type made
    from a slice (decision 17). Today a slice inside a record is
    compared by its contents, and 78 of 2,661 record types hold one that is not text; `==` on
    records is four days old and little rests on it.

    Where a run of any length would be wanted as one value was looked for the same day, so that
    it need not be guessed at later. In Strata's code it is wanted in one way only: comparing
    two runs item by item. 54 functions do that, 51 of them on text or bytes, which `==` and the
    comparison of bytes take over; two of the rest order big numbers; one compares two runs of
    records. Tests add 39 loops that assert item by item. No map is keyed by a run, and no text
    is made only to be a key. Elsewhere it is wanted as a key: a path as its parts, a set of
    states while an automaton is built, the list of types that names one instance of a generic
    function. What covers it without a new type: comparing two runs is a function with a name,
    as M361 already plans; a key of a fixed number of things is a tuple, a record or an array;
    a key that is a run of plain numbers is its bytes seen as a `str` through a row, which was
    tried and works (`[7, 42, 9]` found again from another array, a shorter run and a differing
    run kept apart). What is left is a run of things that are not plain numbers, records with
    text or pointers in them, as a key. Decision 17 serves it.

    Strata's own compiler is the nearest case, and was looked at. Written in Rust, it keys maps
    by a list of types (`HashMap<Vec<Ty>, StructId>`, and an instance of a generic function by
    its module, its name and its type arguments), and compares two types with `==` throughout,
    a type there being a tree. The compilers written in Strata so far (`examples/self_*.str`, 29
    of them) do neither: a type is a number or a name, an instance is found by walking a list,
    and none uses a map. A whole compiler in Strata would meet both: its keys, which a run of
    type numbers seen as a `str` serves, or the name an instance is given in the program it
    writes; and `==` on a type that holds a slice of types, which this decision refuses. It would
    give each type a number and compare numbers, as compilers do for speed, or write the
    comparison once. Five types in the code today are trees of this kind, the values of JSON,
    TOML, CBOR and MessagePack and one of the font kit's. With decision 17 it writes its lists of types as such a type and both are served, which
    was tried.
17. **A type made from a slice with `distinct` is a run taken as one value,** compared and hashed
    by its contents, and a `str` is the one the language gives. This is what a tree wants of its
    branches, and what the user was after in asking for views said outright: the mark goes on the
    value, and a plain slice stays the view. It adds no mechanism. What the compiler adds for
    `str`, it adds for every such type: `==` on one that stands alone, a piece of it keeping its
    type, a loop over it. Turned down: comparing every slice by its contents, as Rust, D and Swift
    do, which decision 16 refuses; a second operator for sameness of place beside `==`, as D and
    Python have; a comparison of the writer's own that `==` would call, which is overloading; and
    leaving it to numbering each run once, which works and is how compilers go fastest, and
    stays open to whoever wants it.
18. **What is done through a view is the programmer's to mind, and Strata checks what it can.**
    Strata says of a binding whether it may change and says nothing of a pointer, a row or a
    slice. That stays. Nothing is added to the language: no view that is only read, no mark on
    a parameter. The user's ruling, 2026-12-20, after Astra's review asked what may be done
    through a view and a survey of how other languages answer. What there is in its place:
    - **A constant written** (a literal, a global `let`) stops the program, in every build, and
      says that a constant was written. Run by the compiler, it is refused. Both are so today
      but for the message.
    - **A `let` changed through a view of it,** or a parameter: `--debug` builds stop the
      program when its scope ends and name it. Other builds do not look, as they do not look
      for a sum that overflows.
    - **A key changed while a map holds it:** `--debug` builds keep each key's hash and compare
      it when the map grows, sorts, loses a key or is freed (MAPS.md). It is caught then, not
      when it is done.
    - **A `str` is not written through.** Assigning to a byte of one, and taking the address of
      one, are refused when compiling, which is the only time such a write can be told from any
      other. No function does either today.
    - **`^`, `.ptr` and `as` are the ways across,** unchecked by their meaning: who writes them
      has taken it on.
    - **A view that outlives what it views** is use after free, which the heap of `--debug`
      builds and `rails` answer already. A key freed under a map is that and no more.

    Not caught outside `--debug` builds: a local `let` changed through a view, a key changed
    under a map, a key freed under one.

    Turned down, each as a thing added to the language that the faults did not earn: none of
    them was found by a program going wrong.
    - A view that is only read, marked on every reader as C and Zig have it: 6,250 to 8,800
      parameters here. Russ Cox built it for Go and advised against it; Nim's author and C3
      give the same case.
    - The same with the mark on what is written (`var` on a view), one rule that covers every
      case: 2,200 to 4,800 parameters, and every writing method refused on a `let`.
    - A mark on the parameter alone, as C3 and Ada have.
    - A check the compiler works out from each function's body: blind through an interface,
      and a writer is one.
    - A literal that is only ever a `str`: takes back that a literal is given its type, for a
      fault that already stops the program.
    - A literal filling an array of bytes of its length (`var b: [5]u8 = "hello"`), for bytes
      that may be written: looked at and dropped with the rest, once the checks above were
      chosen in place of any change to what a literal is.

## The library side

Surveyed on 2026-12-20, after the core, and decided. Two things were taken first, and a third
when `std`'s signatures were gone over:

- **Bytes are underneath.** A file's contents and what a writer takes are bytes, and text is
  handed to them through `^`. A literal needs nothing written, taking the type it is given: of 312
  calls of `write_str` today, 209 pass one.
- **Nothing is implemented twice.** A function lives with what it is about. One that makes sense
  for both, such as a search, has one body, on bytes, and an entrance for text that hands it
  `^s[..]`. The pairs such as `crc32` and `crc32_bytes` become one function each: their text
  forms are called 46 times and their bytes forms 44.

- **A writer keeps one text form.** The interface's one method takes bytes, and `write_str` is
  written once on the interface's name, not once in each writer:

  ```strata
  type Writer = interface {
      fn write_some(self, b: []u8) -> i64
  }

  fn Writer.write_str(w: Writer, s: str) -> i64 {
      return w.write_some(^s[..])
  }
  ```

  The method is `write_some`, as a `Reader`'s is `read_some` (STD_NET_FILES.md, decision 8): it
  writes what it can and says how much, and `File.write`, which writes all or fails, and
  `ByteBuf.write` keep their names and what they give back.

  That declaration, and a call of it by its path, work today. `w.write_str(s)` does not reach
  it, for two reasons found in the checker on 2026-12-20, neither with a reason written down:
  a call on an interface value stops when the interface has no such method, before the search
  for a function that every other type gets (`src/sema.rs`, the step marked 3b); and the value
  before the dot is taken only as it is or by its address, where an argument would be made the
  interface. Of the calls of `write_str` today about 107 are on an interface value and 146 on a
  writer itself, most of those `bin.Writer`. A text form over the interface costs a writer
  nothing where its type is in view: timed at 5 ns beside the method itself, the call made
  direct by the optimizer.

  The first reason is a bug by REFERENCE.md's own words, which give `x.f(...)` as `f(x, ...)`
  with no exception, and mending it is enough for the calls on an interface value. The second
  is not enough for a writer itself: a call with a dot looks for its function only where the
  value's type is declared and among the caller's own names, so a `ByteBuf`, declared in
  `std.buf`, does not find a function of `std.io` or `std.fmt` however its value is converted
  (tried: `sb.write_bounded(...)` is found for `fmt.StringBuilder` and not for `buf.ByteBuf`).
  Reaching it would mean looking among the interfaces a type fits, which is a feature of its own
  and wider than text: 316 functions across `std` and the kits take an interface value first,
  278 of them an `Allocator`. It is not decided here, and interfaces being structural by design argues against it. A
  writer itself keeps a `write_str` of one line that hands on to the interface's (carried, not
  ruled on). The first reason was BUGS.md, 389, and was mended the day it was logged.

- **Text is ordered by a named function, and has no `<`.** Two, for two uses:

  - `compare`, by bytes, giving a negative number, zero or a positive one, as `std.sort` takes
    and as `MATH.md` gives `math.compare` for numbers: `sort.quicksort(names, str.compare)`. Of
    two texts where one begins the other, the shorter is first. It is zero exactly where `==`
    holds. It is about bytes, so it has one body on bytes and `str.compare` as text's entrance.
    `std.heap` is the one place that cannot take it, asking for `less: fn(T, T) -> bool` where
    18 other functions of `std` and the kits ask for `cmp: fn(T, T) -> i64`; it changes to
    `cmp` (the table below).
  - `str.compare_ignore_case`, for names that people or Windows hold the same whatever their
    case. It is about text and has no form for bytes. It folds the letters of ASCII alone, and
    says so in its comment, as what works a certain way does in Strata; it is zero exactly where
    `eq_ignore_case` holds.

  Text is a thing, as a record and an array are, and those have no `<`. For UTF-8 that is well
  formed the order of bytes is the order of code points; it is not the order of an alphabet, and
  a name can say so where an operator would not. Nine functions across `std` and the kits order
  text by hand today: two are `compare` written twice, two ignore case, and five order version
  numbers and stay where they are.

- **Where text meets Windows and C,** surveyed on 2026-12-20. Nearly all of it was designed
  already, or follows from what is above:

  - Windows is called through its `W` functions, and text goes to and from UTF-16 by one pair in
    `std`: `mem.wide_temp` and `mem.utf8_from_wide`. They lose nothing. Half a surrogate pair,
    which a file's name may hold, is written as the three bytes its number takes and read back,
    which is the encoding called WTF-8; the text is then not UTF-8, which a `str` need not be,
    and the comment says so. A text with a zero byte in it, or that is not UTF-8 otherwise, is
    refused. `utf8.to_utf16` and `from_utf16` are the strict pair, for text that is exchanged.
  - UTF-16 needs no type. A `^u16` is Windows' text that ends in a zero, and a `[]u16` the same
    with its length; the bindings take the first already.
  - C's text needs no type either: it is a `^u8`, a row that ends in a zero. Its length is found
    by reading to the zero, and its text is a view of it. A text that goes to C is copied with a
    zero after it, and refused if it holds one, as `wide_temp` refuses it; `std.dynlib` has that
    copy privately, and it becomes one function of `std`.
  - The `A` functions are not given text. That was BUGS.md, 317, and holds in `std` today: the
    62 calls of them left pass constants or nothing.
  - Two bugs were found and logged, neither of them of this design: a folder's listing gives
    half a surrogate pair as the replacement character, so the name no longer names its file
    (390); and text that is not ASCII, printed to a console, shows as other characters, the
    console reading bytes in its own code page (391).

  One thing was true and not written down, and the user ruled that it be promised: a text
  literal is followed by a zero byte that its length does not count ("Literals", above, and
  decision 15). The linker has always written it. The 1,219 literals that write `\0` at their
  end, 1,210 of them made by the Vulkan kit's generator, carry two zeros and a length one too
  long, and lose the `\0`.

- **A loop over a text gives its bytes,** as it does today: they are its items. Code points are
  `utf8.code_points(s)`, as today. Nothing decodes behind a loop. Go's and Odin's loops give code
  points and Rust makes the writer choose; of Strata's loops over text 863 go by index, 147 by
  item, and 5 ask for code points.
- **Building text needs nothing new.** Text is built through `fmt.StringBuilder` (111 made) and
  `fmt.format` (298 calls), and both hand back a `str` already; the one `as str` is inside them.
  A number written into bytes hands back the text written (`num.format_f64`, above). Of 400 local
  byte buffers about 22 are then used as text; the rest hold bytes that are not text. No operator
  joins text.
- **Where the helpers live,** which the user left to what a reader arriving from another language
  would guess. Looked up on 2026-12-20: Go and Odin keep what is done to bytes in a `bytes`
  module beside their `strings`; Zig keeps it in `std.mem`, having no text type.

  | What | Where | As in |
  | --- | --- | --- |
  | Comparing, ordering, searching and counting `[]u8`: the bodies that `std.str`'s entrances hand on to | `std.bytes`, new, under the names `std.str` has | Go's `bytes`, Odin's `core:bytes` |
  | Memory and rows: allocating, copying, moving, filling | `std.mem`, as now | |
  | A number or a record read out of bytes, checked: `at[T]`, a view, a slice of records | `std.bin`, beside its readers | Go's `encoding/binary` |
  | C's text: its length, a text seen in it, a copy of a text with a zero after | `std.str` | Odin's `strings` |
  | Text to and from Windows' UTF-16, the pair that loses nothing | `std.utf8`, beside the strict pair, moved from `std.mem` | Zig's `std.unicode`, which holds both |

  The last moves 83 calls. It is with memory today only because it takes its room from the
  thread's temporary memory; nowhere else looked at keeps it there.

- **`std`'s signatures were gone over on 2026-12-20:** 254 public functions in 31 modules carry
  text or bytes. About 210 are about text already and do not change (paths, names, formats,
  parsing, the registry, the clipboard, logging). The rest, by the two rules:

  | Today | Becomes |
  | --- | --- |
  | `fs.write_file(path, data: str)`, `append_file` | `data: []u8` |
  | `fs.read_file(path, arena) -> str` | `-> []u8`, with `fs.read_text` beside it, one line over it |
  | `io.read_all() -> str`, `read_exact() -> ?str` | bytes; `read_line` stays text |
  | `io.Writer`'s `write_str(self, s: str)` | `write_some(self, b: []u8)`, and one `write_str` on the interface's name |
  | `Socket.send(data: str)`, `Socket.recv(...) -> str`, `Child.write_input(t: str)` | bytes |
  | `proc.Output`'s `stdout` and `stderr`, `str` | `[]u8` |
  | `testing.fixture(path) -> str` | `-> []u8` |
  | `utf8.is_valid(s: str)` | `(b: []u8)`: it is what is asked before `as str` |
  | `num.format_f64(x, out: []u8) -> i64`, `format_f32` | `-> str`, the text written, so the one `as str` is inside |
  | a row and its length as two parameters (`crc32_raw(ptr: ^u8, len: i64)`, `Socket.recv(buf: ^u8, max_len)`) | a slice |
  | `crc32_raw`, `crc32_bytes`, `crc32`, and so for `fnv1a_64`, `xxhash64`, `murmur3_128`; `siphash24` and `siphash24_str` | one function each, on `[]u8`: 13 become 5 |
  | `bin.Reader.from_str`, `MmapView.as_str`, `UdpSocket.send_str_to`, `Pipe.write_str`, `str.eq`, `testing.same_text` | gone: `^`, `as str` or `==` at the call says it |
  | `heap.Heap.new(alloc, less: fn(T, T) -> bool)` | `cmp: fn(T, T) -> i64`, as `std.sort` and 17 others take, so that `str.compare` and `math.compare` are handed to it as they are. Not of text, and set down here with the ordering it follows. Three callers: `kit/ds/astar`, `kit/ds/dijkstra`, a test |

  Kept as they are: `io.print` and its kin, which are about text (496 calls); and the functions
  that read some bytes as text and say so in their names (`Reader.read_str`, `ByteBuf.peek_str`,
  `Pipe.read_str`). `fs.read_text` was ruled on by the user, and the heap's `cmp` on 2026-12-21. The rest of this
  list was proposed and taken with "add what is needed", and should be read over before it is
  built.

  The heap was timed both ways before it was changed, a million items pushed and popped, ns an
  item: numbers 167 to 171 with `less` and 154 with `cmp`; records of two numbers 219 to 236
  and 216 to 229. The three-way form costs nothing.

Nothing of the library is open. **Maps** are designed in MAPS.md, which took the place of what
was first set down here; what text settles for them stands: a `str` is a key by its contents, a
slice is not a key (decision 16), and `StrMap` and `StrSet` are the plain map owning copies of
its keys. The kits follow, as work and not as a question ("What must change").

## Still to decide

Nothing. What follows waits on other work, was handed on and decided since, or is to be
measured. None of it is a question.

**Waiting on the math work (ROADMAP.md, M390 and M393):**

- Searching and scanning text 32 bytes a step. `MATH.md` already has what it needs: `math.eq` on
  an array and a number, `bits.mask` for a bit an element, a `[32]u8` held in one register, and a
  processor that always has AVX2. Rows give the rest, the next 32 bytes seen as one array:

  ```strata
  let block = (&p[i] as *[32]u8).*
  let m = bits.mask(math.eq(block, target))
  if m != 0 { return i + bits.ctz(m) }
  ```

  Nothing of text's own has to be designed for it. The library's searches are written a word at a
  time first, and their insides change when that work lands, with no signature changing. It is
  worth having for long scans (a search, checking UTF-8, counting lines) and adds nothing for
  short text, which is most of what is compared.

**Handed on to the design of choices, and decided there:**

- Whether a choice may give its variants the text they are spelled as outside the program, so that
  `Kind.parse` fits real keys. Decided in REFLECT.md (decision 11): a text given to each variant where it is declared.

**Handed on to the design of patterns and of `std.reflect`, and decided there:**

- (Decided since, as decision 16: a slice is not compared, nor what holds one. `std.reflect`'s
  plan then has no step for a slice.)
- Whether a text literal is a pattern, which reopens the ruling of 2026-12-15. (Decided since:
  it is. PATTERNS.md, decision 7.)
- A `match` on text builds a table when compiling. Such tables are worked out today for every
  program that imports their module, used or not (PERFORMANCE.md, 62), and more of them make
  that worse: working out a constant only when it is used wants doing with or before patterns.
  The table's cost in time to build and in the size of the program is to be measured with its
  speed. (Decided since: a fixed value is worked out only if it is used. REFLECT.md, decision 9.)

**To measure before any of it is built:**

- How many places cross between text and bytes, counted by a compiler.

## Put right after a review

Astra read this document and MAPS.md on 2026-12-20. Each point was tried or read before it was
taken up. For text, these held:

- A literal given the type `[]u8` can be written into, and the program dies: decision 18.
- The interface's `write` and `ByteBuf.write` do not agree, nor the `File.write` planned in
  STD_NET_FILES.md, which was found there on 2026-12-21 after being reported as not found: the
  interface's method is `write_some`.
- The compiler running code itself has no zero after a literal: "What must change".
- What `==` does with a run that holds itself, and with items it cannot compare: "Equality".
- `io.Buffered.flush` loses what its writer did not take: a fault in `std` as it stands, logged
  as BUGS.md 393.


## The order of the work

1. This document.
2. A survey of the library side, as this was surveyed, and its design.
3. `std.reflect`'s redesign, given the three requirements: REFLECT.md.
4. Pattern matching: PATTERNS.md.

Building follows the pointer work, which is in the same files.

## What was checked

**Tried on the compiler of 2026-12-20,** each as a small program:

- Today: `s[0]` is a `u8`; `^s[1]` is a `^u8`; a slice of that row is a `[]u8`; `^s[0..2]` is
  refused; `^str` as a type is a row of texts; `==` on a `str` and on any `[]T` is refused; a
  record or a tuple holding a `str` is compared by contents; `HashMap` takes a `str` key by its
  contents.
- A stand-in, `type Text = distinct []u8`: takes a literal, is indexed, has `.len` and `.ptr`,
  takes methods, is compared by contents inside a record, is written by `fmt` as text, and is a
  `HashMap` key by contents. It is refused by `==`, by `loop`, and by a function over `[]T`
  without `as`; and a slice of it is a `str`. Those four are what the compiler must add.
- The three ways to compare bytes, and a text's first four bytes read as a number, at run time and
  when compiling. A row of bytes seen as a packed record.
- Reads of words through rows at addresses that are not aligned pass a `--debug` build.

**Measured,** best of five to seven runs on one machine that was doing other work, over 106 keys
taken from `kit/synth/instrument.str` (1 to 13 bytes) with one lookup in nine a miss, every
program agreeing on a checksum. Nanoseconds:

| Comparing short text | `str.eq` today | Proposed | C (MSVC `/O2`) | Rust |
| --- | --- | --- | --- | --- |
| Two texts, half of them equal | 9.6 | 7.1, words with the last overlapping | 8.3 | 11.1 |
| Against `"chain"` | 4.0 | 2.0, the length then one compare | 2.0 | 2.2 |
| Against `"category"` | 3.1 to 4.6 | 1.8 | 1.4 | 2.0 |

| A chain of 106 tests, each arm its own code | Keys in no order | Keys repeating |
| --- | --- | --- |
| Strata today, calls of `str.eq` | 157.2 | 148.6 |
| Strata, each `==` written out as proposed | 32.7 | 20.9 |
| C, the length and `memcmp` | 29.0 | 15.0 |

**Measured for the design of patterns, and kept here so it is not lost.** The same keys, chosen by
a `match` written out by hand in each way:

| Giving a value | Keys in no order | Keys repeating |
| --- | --- | --- |
| Strata: `Kind.parse`, as the compiler builds it today | 19.2 | 3.8 |
| Strata: by length, then words as numbers | 16.9 | 3.9 |
| Strata: `StrMap`; `HashMap[str, i64]` | 26.9; 32.7 | 17.7; 22.7 |
| Strata: a perfect hash, every read inside the text | 6.2 | 2.9 |
| The same, its tables built by Strata when compiling | 6.3 | 2.8 |
| Strata: a perfect hash, two masked reads | 4.5 | 3.2 |
| C: by length then words; perfect hash; masked | 17.3; 6.7; 3.8 | 3.0; 3.0; 2.6 |
| Rust: `match` on `&str`; by words; `HashMap` | 15.1 to 15.8; 16.6; 27.0 | 4.1; 2.9; 18.9 |
| C#: `switch` on a string; `Dictionary` | 30.0; 22.9 | 6.9; 11.2 |

| Each arm its own code | Keys in no order | Keys repeating |
| --- | --- | --- |
| Strata: by length, then words | 17.7 | 3.6 |
| Strata: a perfect hash, then a `match` on the arm's number | 17.3 | 4.3 |
| Strata: a perfect hash, then a table of functions | 16.0 | 4.2 |
| Strata: `Kind.parse`, then a `match` on the variant | 21.7 | 5.4 |
| Rust: `match` on `&str`; a perfect hash, then a `match` | 15.3; 13.8 | 4.2; 2.8 |
| C: by length then words; a perfect hash, then a `switch` | 17.2; 16.3 | 2.8; 3.2 |

What those say: where a `match` on text gives a value, a perfect hash found when compiling is two
and a half to three times faster than any compiler's own `match`, and C ties it only when the hash
is written by hand. Where each arm is code, every way lands between 14 and 18 ns, because the
processor cannot guess a jump to one of 106 places. `Kind.parse` already builds a decision tree
(`src/sema.rs`, `make_choice_parse`), which is most of a `match` on text. The masked reads take
bytes past the text's end, inside its page; all 106 keys were tried ending on a page whose
neighbour cannot be read, with no fault and no wrong answer, but a tool that checks memory would
report them.

**Tried for the design of the library,** each a small program on the same compiler, to see what
rows allow:

- One checked reader for every number type, `fn at[T](b: []u8, i: i64) -> ?T`, reading through
  `(^b[i] as ^T)[0]`. `std.bin` has 22 readers and writers, one for each type and byte order,
  called 4,518 times; this would stand for those of the machine's own byte order.
- Bytes seen as one record, and as a slice of records, nothing copied, each refused when the
  bytes are too few.
- A row as C's string: `GetCommandLineA()`'s text taken at the length Windows gives, and a literal
  with its zero handed over as a row. No type for C's strings is needed; `^u8` is one.
- A cursor that is two rows, a place and an end, parsing `640x480@60`.

**Measured for the design of the library.** Finding a byte that is the last of the input, in
nanoseconds. The last two columns are C (MSVC, `/O2 /arch:AVX2`) standing in for what M390 and
M393 would make, since neither is built:

| Input | `str.find_byte` today | A word at a time, Strata; C | 16 at a time, C | 32 at a time, C |
| --- | --- | --- | --- | --- |
| 16 bytes | 5 to 6 | 4; 3.0 | 2.2 | no gain |
| 64 bytes | 17 to 18 | 8; 5.8 | 2.8 | 3.0 |
| 256 bytes | 75 | 26 to 33; 26 | 9 | 5 to 6 |
| 4,096 bytes | 959 to 972 | 419 to 424; 289 to 299 | 124 to 138 | 70 to 72 |

The word-at-a-time search agreed with `str.find_byte` at each of 300 places and on a miss.
Strata's is slower than the same loop in C, which is the compiler's code for that loop and not
the method. The old `msvcrt.dll`'s `memchr` ran no faster than `str.find_byte`; the C compiler's
own could not be timed, its calls being removed.

**The kernels of `tests/measure`,** whose times for 1.8.3 are in that commit's message, built
again with the compiler of 2026-12-20 on the same machine (best of three, milliseconds): `sum_i64`
188 (209.6 recorded), `dot_f64` 320 (331.2), `fib` 129 (157.8), `sieve` 202 (214.9), `matmul` 127
(115.2), `count` 157 (161.5), `particles` 56 (58.1), `collatz` 331 (337.7), `bubble` 41 (33.5).
The record stands as the baseline to measure the four changes against.

- The four changes are not expected to move these nine. Their loops hold no wide constant, no
  `~a & b` and no test that could be left out; `sum_i64` is four instructions already. Where
  they trail Rust and clang it is for other reasons: `sum_i64` and `count` are worked many
  elements at a time there, and `fib` is the cost of a call.
- `count`, a byte counted in 16 MB, is text's kind of loop: 160 ms a byte at a time, against
  Rust's 29.7 and clang's 28.3 in the record. Written a word at a time through a row, with
  `math.popcnt`, it is 47 ms with the same answer. That loop is 15 instructions and three of the
  four changes apply to it; 32 bytes at a time waits on M390 and M393.
- Nothing in the nine measured the kind of loop the four changes are for, so four were added to
  `tests/measure/kernels.str` and its twin on 2026-12-20: a search, a count, a comparison and a
  hash, each a word at a time and each holding constants of 64 bits. Before any of the four
  changes, by `tools/measure.py kernels` (milliseconds; Rust for a plain x86-64, and for
  x86-64-v3):

  | | Strata | Rust | Rust v3 |
  | --- | --- | --- | --- |
  | `count_word` | 47.0 | 31.8 | 17.5 |
  | `hash_word` | 46.9 | 47.0 | 46.9 |
  | `find_word` | 41.4 | 31.6 | 27.8 |
  | `same_word` | 54.9 | 72.2 | 56.0 |

  These are what to measure the changes against, and are recorded in
  `tests/measure/results.jsonl` as "word kernels added, before TEXT.md's four changes" (strata
  1.8.4, 2026-12-20). That record holds `bubble` at 41.0 where the one before it, of 1.8.2, has
  33.5: a slowing that is not of this work, and that the tool will no longer mark, the newer
  record being what it compares with.
- `collatz` trails clang by half. Its loop multiplies by three with `imul`; writing that as
  additions made it a branch and slower (553 ms), so what it needs was not found.

**The perfect hash again with `bits.rotl`,** which the first measurements should have used: 6.0
and 2.6 ns where the shifts gave 6.1 and 2.8, the same with its tables built when compiling, 4.2
and 3.0 with masked reads, and no change where each arm is code. The figures above stand.
`bits.rotl` works when compiling.

**The code Strata makes for these loops,** read beside what MSVC makes for the same C
(`strata disasm`, and `cl /O2 /arch:AVX2 /FAs`), because the word-at-a-time search ran in 420 ns
in Strata and 290 in C:

- The search's loop is 14 instructions in Strata and 10 in C. The four more are numbers 1 to 3 of
  "What must change", and the subtraction: two constants of 64 bits made again on each pass (the optimizer's pass for
  moving work out of loops, `licm_fn` in `src/opt.rs`, does not count a constant as worth moving), a subtraction done
  as a load, a negation and an addition, `not` then `and` where C has `andn`, and a `test` after
  an `and`.
- Handing the two constants in as parameters, so that they sit in registers, took 421 ns to
  about 390; writing the subtraction as an addition as well, to about 385. The other two cannot
  be tried from a program. With all four the loop is C's, instruction for instruction, so C's
  290 ns is what to expect; that was not confirmed.
- In the perfect hash's lookup, a rotate written with shifts is four instructions;
  `bits.rotl` is one, and the lookup should have used it.
- In the comparison of two short texts, `a == b && c == d` makes the first answer a 0 or a 1 and
  then tests it: three instructions that a branch on the comparison would not need (number 4).
  This is on the path for texts of 2 to 7 bytes, which is most of them.
- Where the search finds its byte, `ctz(z) / 8` is the four-instruction form of dividing a number
  that might be negative. It runs once a search, and nothing else in the code divides such a count.

None of these is about text. They are what code that works a word at a time needs, and text is
where Strata will first have much of it.

**How other compilers do the same,** searched on 2026-12-20 and read as summaries:

- LLVM has a pass of its own for constants that cost something to make
  (<https://llvm.org/doxygen/ConstantHoisting_8cpp_source.html>): the target says which fold into
  an instruction for nothing, and a guard keeps a constant from being made more often than
  before. Its pass that moves work out of loops leaves to the back end the making again of a
  value when registers run short (<https://llvm.org/doxygen/LICM_8cpp_source.html>). Strata's
  emitter has that second half already.
- Leaving out a `test` is safe only where the instruction before leaves the overflow flag as
  `test` would. LLVM had this wrong for signed comparisons and mended it
  (<https://reviews.llvm.org/rL332389>, and its PR48768); GCC still misses cases
  (<https://gcc.gnu.org/bugzilla/show_bug.cgi?id=98977>). Hence number 2's limit.
- How much a `test` left out saves depends on the processor. Intel's join `and` with the jump
  after it into one step; AMD's joined only `cmp` and `test` until Zen 3
  (<https://www.corsix.org/content/x86-macro-op-fusion-notes>). The measurements here are from
  one machine, an Intel Core i5-9600K, of the kind that joins them: on an older AMD the gain
  from number 2 would be smaller.
- Knowing a rotate from shifts is a long tail in LLVM, with bugs where the amount is not a
  constant (<https://llvm.org/PR51575>). Strata has the operation by name and needs no such
  matching.
- From memory, not looked up: that `andn` sets the zero and sign flags and clears carry and
  overflow, and takes no constant as an operand.


**Ordering text,** written both ways and each checked against the other on 20,480 pairs, with
none differing: a byte at a time, as the kits write it, 6.5 ns for short keys in pairs at random
and 49.4 ns for two paths of 96 bytes that share their first 80; a word at a time through rows,
which finds the first word that differs and then the first byte in it, 7.0 ns and 8.3 ns. It was
handed to `sort.quicksort` as it stood. Go, Rust and Zig order text by its bytes
(<https://golang.google.cn/src/strings/compare.go?m=text>,
<https://www.openmymind.net/Sorting-Strings-in-Zig/>); that bytes in order are code points in
order is a property of UTF-8 (<https://unicodebook.readthedocs.io/unicode_encodings.html>).
Read as summaries.

**Where text meets Windows and C,** tried on the compiler of 2026-12-20:

- A file was made whose name holds half a surrogate pair, through `fs.write_file`; Windows gave
  its name's units as `0068 0061 006C 0066 D800 002E 0074 0078 0074`. `fs.list_dir` gave the
  name back with the replacement character in its place, and the file could not be read by that
  name (BUGS.md, 390).
- A program run in a console of its own printed `é€!` and read back what the console held:
  `├⌐Γé¼!`, the console's output code page being 437 (391).
- The byte after each of three literals is zero, and `lstrlenA` of each literal's row is its
  length. The byte after a piece of a literal is the literal's next byte. The byte after the text
  `mem.utf8_from_wide` makes is zero, as its comment says.
- Read in full, not as summaries: Microsoft's "Use UTF-8 code pages in Windows apps"
  (<https://learn.microsoft.com/en-us/windows/apps/design/globalizing/use-utf8-code-page>: the
  `A` functions work in UTF-8 only from Windows 1903 with a manifest, and not for GDI) and
  "Console Code Pages" (<https://learn.microsoft.com/en-us/windows/console/console-code-pages>);
  Rust's `Stdout` (<https://doc.rust-lang.org/std/io/struct.Stdout.html>: on a console it
  refuses bytes that are not UTF-8); Python's PEP 528 (<https://peps.python.org/pep-0528/>);
  Zig's reference on string literals (<https://ziglang.org/documentation/master/>: ended by a
  zero, and so given where C's text is wanted); and the opening of the WTF-8 specification
  (<https://wtf-8.codeberg.page/>: for use inside a system, not for what is exchanged).

**Maps,** measured on 2026-12-20, each program giving the same sums. Nanoseconds an operation,
for keys put in, found in another order, and looked for when absent. Text keys are 20 bytes.

| A thousand keys | Put | Found | Absent |
| --- | --- | --- | --- |
| Strata `StrMap` | 147 to 175 | 26 to 27 | 27 |
| Strata `HashMap[str, i64]` | 97 to 102 | 31 | 25 |
| Strata `HashMap[u64, i64]` | 77 to 106 | 17 to 18 | 19 |
| Rust, `&str` keys: its own hash; the hash Strata uses | 83; 66 | 24; 16 | 18; 7 |
| Rust, `u64` keys: its own hash; the hash Strata uses | 72; 46 | 20; 6.6 | 14; 4.1 |
| C#, `string`; `ulong` | 40; 20 | 26; (59) | 16; 9 |

| A million keys | Put | Found | Absent |
| --- | --- | --- | --- |
| Strata `StrMap` | 313 | 225 | 112 |
| Strata `HashMap[str, i64]` | 153 | 200 | 92 |
| Strata `HashMap[u64, i64]` | 105 to 150 | 61 to 88 | 60 to 76 |
| Rust, `&str` keys: its own hash; the hash Strata uses | 443; 376 | 356; 292 | 132; 66 |
| Rust, `u64` keys: its own hash; the hash Strata uses | 125; 103 | 185; 93 | 85; 39 |
| C#, `string`; `ulong` | 126; 77 | 249; 143 | 87; 48 |

- In a table that does not fit the caches Strata's is as fast as either or faster, for a slot
  holds its flag, its key's hash, the key and the value together, so that finding a key reads one
  place, and growing reads no key again. Rust's keeps no hash and reads every key when it grows.
- In a small table Strata's takes two to four times Rust's with the same hash. Its `get` for a
  `u64` is 51 instructions and a call: three multiplies where one would do (a finish made
  necessary by taking the table's place from the hash's low bits), the probe not written in
  line, the key handed over by its address.
- Three other shapes were written in Strata for `u64` keys and timed beside `std`'s:

  | | Put | Found | Absent | Bytes a key |
  | --- | --- | --- | --- | --- |
  | `std`, a thousand; a million | 77 to 106; 111 to 150 | 17; 72 to 88 | 19; 68 to 76 | 67 |
  | The same slots, the overheads out | 63 to 87; 92 to 118 | 12; 52 to 63 | 14; 48 to 62 | 50 |
  | Groups of eight slots under one word of control bytes, read through a row | 35 to 57; 62 to 81 | 10 to 11; 98 to 110 | 6.7; 14 to 22 | 35 |
  | The same with each group's keys and values beside its word | 44; 112 to 116 | 12; 92 to 100 | 6.5; 37 to 39 | 35 |

  The overheads out is better everywhere and changes nothing a program sees. Groups under a word
  of control bytes, which is Go's map since 1.24 and near Rust's and Zig's, are far better at a
  key that is absent, at putting, and in room, and worse at finding a key in a large table, where
  they read two or three places for a slot's one. The word is searched as the search of text is,
  eight bytes as one number; 32 at a time waits on M390 and M393.
- A fifth shape, a control word and three slots in one line of 64 bytes, was tried to see
  whether one shape could read one place for a key found and for a key absent. It could not: with
  three slots a group is often full, and an absent key reads on. And `align` takes no more than
  16, so such a group cannot be declared and was placed by hand.
- Run again when the machine was quiet, a million `u64` keys, put, found, absent: `std` 102 to
  110, 61 to 62, 60; the overheads out 73, 43, 43; groups of eight 46.5, 64 to 66, 11; the same
  with their data beside them 78 to 81, 70 to 72, 30; a line a group 86, 52 to 53, 48. Groups of
  eight are the best or level at a thousand keys in every column, and at a million lose only
  where a key is found, by half. Text keys were not tried in them: there a slot would want its
  key's whole hash kept, as `std` keeps it, so that growing reads no key.
- Read in full: hashbrown's own page (<https://github.com/rust-lang/hashbrown>), Go's account of
  its map (<https://go.dev/blog/swisstable>), and Zig's `hash_map.zig`
  (<https://raw.githubusercontent.com/ziglang/zig/master/lib/std/hash_map.zig>).
- One run each on a machine doing other work; the figures moved by a fifth between runs.

**A run taken as one value,** tried on the compiler of 2026-12-20 with `distinct` types made
from slices, where a slice inside a value is still compared by its contents: two trees of types
of one shape, held in different memory, are equal by `==`, and those that differ in order or in
kind are not, at two levels deep; a record of a module, a name and a run of type numbers is a
`HashMap`'s key, found again from a key built apart; `type Seq[T] = distinct []T` is declared
once for any item. Two of them standing alone are refused by `==`, as a `distinct` slice of bytes
is. Two types that name each other need the run declared first, since a type may name a later
one only behind a pointer, a function type or a slice (ROADMAP.md, M147, which does not say a
slice); an `snode` takes functions alone and is not wanted here. A generic `distinct` type is
named twice over in a message (BUGS.md, 392).

**What may be done through a view,** for decision 18. Tried on the compiler of 2026-12-20:

- A parameter cannot be assigned: `n = 5`, `s = t`, and `p.x = 5` on a record given by value
  are each refused.
- `TABLE[0] = 5` on a `let` is refused, and each way round it is allowed: `bump(&a)`; a slice or
  a row of it written; `let v = Vec.new(...)` then `v.push(1)`. A local is changed. A global,
  and a literal, stop the program with an access violation.
- A record of 16 numbers given by value and written through a slice of it inside the function:
  the function saw 99 and the caller kept 1, whether the caller held a `var`, a `let` or a
  global `let`. A view of a parameter does not reach back.
- Run by the compiler, a write into a literal and a write to a global `let` through a slice are
  each refused: "writes to a constant".
- `fn shout(s: str) { s[0] = 72 }` on bytes that may be written: allowed, and they change. The
  address of a byte of a `str`, then a write through it: allowed.
- A `distinct` slice handed to a sort over `[]T` is refused today; a field of an item written
  through it, and the address of an item, are allowed.

Counted the same day over `std`, the kits, the examples and the tests (about 11,000 functions)
and over Strata3D2 (about 1,900). "Written here" is an assignment through the parameter in the
function's own body; "or handed on" adds those passed to a function of a name that somewhere
writes its own, which is too many.

| A parameter typed | All | Written here | Or handed on |
| --- | --- | --- | --- |
| `*T` | 7,804 | 1,904 (24%) | 3,983 (51%) |
| `[]T` | 848 | 122 (14%) | 251 (29%) |
| `^T` | 988 | 189 (19%) | 353 (35%) |
| `str` | 1,386 | 0 | 189 (13%) |
| All | 11,026 | 2,215 (20%) | 4,776 (43%) |
| Strata3D2, all | 2,819 | 636 (22%) | 1,458 (51%) |

- No function writes through a `str` parameter in its own body: none of 1,386 here, none of 244
  in Strata3D2.
- Of 25,110 `let` bindings in function bodies here, at most 137 have a method called on them
  that writes its own value, 228 have their address taken and 130 their row; of 6,268 in
  Strata3D2, 69 and 56. Most hold a pointer to something else, which is no fault. So the check
  of `--debug` builds looks at about one `let` in a hundred.
- Of 6,916 literals given to a parameter of text or bytes, 5,553 go where it is spelled `str`,
  15 where every function of that name spells it `[]u8`, and 1,337 where functions of one name
  differ.
- A search for a literal handed to a function that writes into it found none: 72 calls matched
  by name, and the 25 read were format texts and the like, only read.
- 114 functions of 10,689 give back a slice or a text of the type they took: 99 text from text,
  and the 15 slices are new output, not pieces. 24 interface methods and 242 parameters or
  fields that are functions are where a worked-out check could not see.

How others answer, in five ways. Nothing said of a view, and text that cannot be changed: Go,
Odin. A mark on the type: C, C++, Zig, D. A mark on the parameter: C3 (`[in]`, `[out]` in a
function's contract, having dropped `const` from its types), Ada, Nim's `var`. Worked out by the
compiler: Nim's strict functions, which took seven years to reach a build. A rule for who may
hold what at once: Rust, the only one that stops an owner writing under a view.

**Wrong, and mended above:**

- That Rust tries each arm of a `match` on text in turn, taken from a library's notes. Built with
  optimization it does not; its `match` was the fastest of the compilers' own.
- That the copied `same_text` helpers compare binary data. Those read compare printed text.
- A constant written by hand for `"chain"`, caught by the check that every program agree. A
  compiler would work these out; the encoding wants tests.

**Not checked:**

- **The survey rests on summaries of the pages below, not on the pages read in full.** Before
  anything is built on a claim about another language, its page should be read.
- Seen since in a summary of Go's specification: its strings are compared and ordered byte by
  byte, and its slices are not compared. Still from memory, with no page looked up: that Go
  compares arrays by their contents; that Rust and C reach a perfect hash through `phf` and
  `gperf`.
- Jai was left out, no page of its own being found. Whether Odin, Hare and C3 take text in a
  `switch`, beyond one example in Odin's documents.
- Go, Zig and Odin were not measured: they are not on the machine.
- Why Rust's hash-then-`match` beat Strata's on the same steps (13.8 against 17.3). The arms were
  of six regular kinds, which an optimizer may merge.
- No change to the compiler was made or tried. The programs that measured these were written in a
  scratch folder and are not in the repository.

## Sources

For decision 18:

- Read in full: Russ Cox, "Evaluation of read-only slices", May 2013
  (<https://docs.google.com/document/d/1-NzIYu0qnnsshMBpMPmuO21qd8unlimHgKjRD9qwp2A>): for, a
  signature says what a call may change and `Write` takes a literal; against, a function giving
  back a piece of its input must be written three times, a function value with the mark and one
  without no longer match, and a view that is only read is not a thing that cannot change. His
  answer was no.
- Read in full: Andreas Rumpf, "Write tracking for Nim, part 2", August 2020
  (<https://nim-lang.org/araq/writetracking_2.html>).
- Read, the page cut short at its end: C3's "Contracts"
  (<https://c3-lang.org/language-common/contracts/>). As summaries of searches: C3's "Changes
  from C" (<https://c3-lang.org/faq/changesfromc>) and Odin's forum on its parameters.
- From memory: C, C++, Zig, D, Ada, Rust; and that a literal is the read-only text type in Go,
  Rust, Zig, D, C# and the rest, C alone letting one be written, which C++ took out in 2011.

For the rest:

Searched on 2026-12-20; see "Not checked" for how far each was read.

- Go: <https://go.dev/ref/spec>, <https://go.dev/blog/strings>,
  <https://go.dev/src/cmd/compile/internal/walk/switch.go> (a `string` is bytes that cannot be
  changed and need not be UTF-8; a `switch` on strings goes by length first).
- Zig: <https://ziggit.dev/t/why-no-builtin-string-type/5326>,
  <https://github.com/ziglang/zig/issues/912>,
  <https://www.openmymind.net/Switching-On-Strings-In-Zig/> (no text type; a `switch` on text is
  refused, and the text is turned into an `enum` first).
- Odin: <https://odin-lang.org/docs/overview/> (`string` is a pointer and a length, compared and
  ordered by its bytes; a loop over it gives runes).
- C3: <https://c3-lang.org/language-common/strings/> (`String` is a distinct `char[]`, `inline`).
- Hare: <https://harelang.org/specification.pdf>, <https://docs.harelang.org/strings/> (`str` is
  always valid UTF-8; bytes become text through a check, or an unsafe form).
- Rust: <https://doc.rust-lang.org/stable/std/str/fn.from_utf8_unchecked.html> (a `str` that is
  not UTF-8 is undefined behaviour).
- Swift: <https://forums.swift.org/t/why-are-string-offsets-so-complicated/19753>.
- D: <https://forum.dlang.org/thread/nh2o9i$hr0$1@digitalmars.com>,
  <https://forum.dlang.org/post/u51cjo$o0c$1@digitalmars.com> (decoding behind an index argued
  over for years, and left out of the next library).
- C++: <https://open-std.org/JTC1/SC22/WG21/docs/papers/2019/p1423r3.html> (a second text type
  added late broke programs).
- Python: <https://peps.python.org/pep-0383> (names of files that are not valid text).
- Elixir: <https://hexdocs.pm/elixir/main/patterns-and-guards.html> (text is bytes; a pattern may
  take a prefix and not a suffix).
