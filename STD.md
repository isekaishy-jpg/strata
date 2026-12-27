# The Pass over `std`

Approved by the user, 2026-12-27, and built by M460 to M481 of ROADMAP.md, Waves 87 to 91. When it is built this file goes, and
what stays true is in SPEC.md, REFERENCE.md and the comments. Surveyed 2026-12-26 at 1.10.5, every module tried in scratch, beside the libraries of 15 languages (C, C++, C#,
Java, D, C3, Nim, V, Zig, Odin, Go, Rust, Hare, Swift, Python).

## What `std` is for

The user's rule, 2026-12-26:

1. **What a programmer would expect to find.** That most languages have a thing is a reason to add it, never a reason to
   take something else away.
2. **What depends on how the compiler works.** A kit is in effect somebody else's library, and its interface may move
   freely; `std` changes with the compiler and is tested with it.

It is not about large or small. Where only a part of a kit leans on the compiler, that part moves and the kit uses it. A
module nobody calls adds nothing to a program, so what is added costs the programs that do not use it nothing, which each
milestone measures again.

`clip`, `reg` and `iocp` stay. `kit.compress` stays whole: it is a finished kit.

## The compiler

Twenty-six costs that `std` cannot cure from its side. Numbers are PERFORMANCE.md's; ns are of an i5-9600K, release. "Outside" is
Rust 1.95 unless it says otherwise. "Proven" is built and tested in a copy, not here. There is no C9: C7 does what it was for.

| | | now | tried | outside | state |
|---|---|---:|---:|---:|---|
| C1 | `Vec.push` is a call, since its rare half is written back into it (189) | 1.61 | 1.17 | 0.63; C++ 1.59 | **proven** in a copy of the compiler, every suite passing |
| C2 | a program that prints "hi", all of it (190) | 42.5 KB | 11.8 KB | 107.5 KB; C 143 KB | **proven** in a copy of the compiler and of `std`, every suite passing |
| | a line of a number, a text and a float with two decimals | 151 | 90 | 116; C 304 | the same |
| | a number alone; a float, shortest | 47; 105 | 15.9; 35.3 | 19.5; 104 | the same, with the float's digits as in the table of speed |
| C3 | checking a program that prints one number (154) | 100 ms | 41 ms | 38; C 48; C++ 984 | all four **proven**, every suite passing |
| C4 | a local whose address is taken once is in memory all its life (172, 183): reading bits | 767 MB/s | 1,986 | 2,590 | **proven** in a copy of the compiler, every suite passing, 150 random programs agreeing |
| | counting in 4,096 numbers; a frame of one filter | 2.9 us; 5.15 | 0.80; 3.78 | 0.50; 3.76 | the same |
| C5 | a collection's length goes through memory at every `push` (189): 4,096 numbers put in a list with room / in one that grows | 1.18 / 1.40 | 0.71 / 0.70 | 0.66 / 0.87; C++ 1.61 / 2.60 | **proven** in a copy of the compiler, every suite passing, 1,290 random programs agreeing |
| | records of 24 bytes; a byte to a `ByteBuf`; a `u32` to a `bin.Writer` | 3.44; 1.81; 1.39 | 0.94; 0.49; 0.66 | 1.44; 0.54; 0.56; C++ 4.15; 1.49; not measured | the same, with the quick halves below |
| | `Deque.push_back`; the same and `pop_front` | 1.86; 2.98 | 0.72; 0.94 | 0.71; 1.71 | the same |
| C6 | "a record, or null" given back is copied through memory, though one field is read (194) | 1.07 | 0.49 | 0.49 | **proven** in a copy of the compiler, every suite passing, 330 random programs agreeing |
| C7 | a function of some size called in a loop is a call; one row of `nav`'s crowd | 21.6 | 10.7 | 8.0 | **proven** in a copy of the compiler, every suite passing |
| | an iterator's `next` that is not tiny is a call for each turn: a walk of German text, a KB | 2,633 | 640 | 466, which checks nothing | the same |
| C8 | which of two items to move is a jump, guessed wrong every other time (191): `sort.stable`, as rewritten, on `i64` | 92 | 41 | 24.4 | **proven** in a copy of the compiler, every suite passing, 180 random programs agreeing |
| C10 | a function kept in a field is called through a pointer, though only one is ever put there: to pop from a heap of 100,000 | 92.8 | 51.5 | 41.8 | **proven** in a copy of the compiler, every suite passing |
| | to pop and push, 1,000 in it, as a search does | 90.3 | 40.5 | 26.9 | the same |
| | to count 4,096 numbers through an interface only one type fills, us | 5.70 | 0.80 | 0.20 | **proven** in a copy of the compiler, every suite passing |
| C11 | room that nobody reads before it is filled is cleared all the same: 1 to 4 records of 24 bytes in a list with room for 64 | 66.5 | 5.8 | 6.4 | **proven** in a copy of the compiler, every suite passing: `mem.unfilled[T]()` |
| C12 | a function kept in a module's `let` is known too late to be written in: `let BY = cmp.compare[i64]`, then the middle of 1,000,000 `i64` by it | 7.40 | 1.34 | 1.34 | **proven** in a copy of the compiler, every suite passing |
| C13 | only four functions of `std.fmt` take a format, so a line of a log is made as text first, wanted or not: written / left out | 903 / 476 | 202 / 12 | 242, written by hand | **proven** in a copy of the compiler, every suite passing |
| C14 | a function handed on through another is called through a pointer: `sort.sort` made from `sort_with`, `i64` / records of 32 bytes, 10,000 of them, by two orders in one program | 52.8 / 91.6 | 15.8 / 39.6 | 10.5 / 21.5 | **proven** in a copy of the compiler, every suite passing |
| C15 | `math.sum` and `dot` of floats take each number out of its register to add it, and `transpose` leaves tables with a side of two to be moved number by number: `dot` of 8 / 32 `f32`, two channels woven, a pair | 6.8 / 16.0 / 2.00 | 0.90 / 1.6 / 0.22 | 1.7 / 4.6; C 0.34 | **proven** in a copy of the compiler, every suite passing |
| C16 | a record's defaults are known to the compiler alone, so no reader can leave a field out | none | `TypeInfo.start` | serde: `#[serde(default)]` on each field | **proven** in a copy of the compiler, every suite passing |
| C17 | `[]` is refused, and that `mem.view[f32](null, 0)` is the way is hard to find: 8 places in `std` and the kits have it, 40 lines cut a made-up list to nothing, `[1.0 as f32][0..0]` | an error | `[]` | `&[]` | **proven** in the same copy; a small change to the language |
| C18 | a pointer taken out of a record given by value is held to be any of its pointers, so `reflect.of(&x)` cannot be handed to what may name the type in its error (bug 791) | good code refused | taken | taken | **proven** in the same copy; what does leak is still refused |
| C19 | `n / d` and `n % d` side by side are two divisions: a number taken apart into hours, minutes and seconds / digits in a base that is given, 14 each | 2.03 / 99 | 1.53 / 76 | 1.47 / 66 | **proven** in the same copy, every suite passing |
| C20 | narrow numbers are cut to their width after every step, and a rotation takes a copy first: SHA-256 as the kit has it, GB/s | 0.188 | 0.274 | 0.349 | **proven** in the same copy, every suite passing, 65 random programs agreeing with Rust; compiling takes as long, programs are the same or up to 1 KB smaller |
| C21 | `as` from wide numbers to narrow ones goes one number at a time, an array's too: digits read as bytes, 32 at once, GB/s | 1.29 | 7.6 | 0.12, the crate `hex` | **proven** in the same copy, every suite passing, all pairs of widths against one number at a time |
| C22 | a fence that orders all (`SeqCst`) is `mfence`: an item pushed on a `WorkDeque` and popped again, ns | 20.2 | 14.4 | 14.2, `crossbeam` | **proven** in the same copy, every suite passing; two threads that must not both read the old value do so up to 63,000 times in a million without a fence, and never in 4 million with it |
| C23 | a loop that stores what it makes of its own count goes one number at a time (179), 4,096 of them: `i32 = i * 3` / `u8 = i` / `i64 = (from + i) * 3` | 0.29 / 0.23 / 0.36 | 0.05 / 0.012 / 0.11 | 0.05 / 0.012 / 0.08; C 0.05 / 0.012 / 0.12 | **proven** in the same copy, every suite passing, 90 random programs agreeing with Rust |
| | `f32 = i * k` / `f64 = i * k`, the count known to be small | 0.46 / 0.42 | 0.06 / 0.14 | 0.82 / 0.57; C 0.84 / 0.58 | the same |
| C24 | one multiplication of `i64` keeps a loop from being worked by rows (195): letters summed by a choice, times 3 / `v[i] *= k` / the sum of `v[i] * 3` | 2.51 / 0.37 / 0.36 | 0.29 / 0.19 / 0.12 | 0.23 / 0.16 / 0.09; C not measured / 0.17 / 0.09 | the same |
| C25 | an array worked by rows shares its place in the frame with no other: two of 4,096 bytes, one after the other | 8,192 bytes | 4,096 | not measured | the same; 30 random programs of arrays in scopes and loops agreeing with Rust |
| C26 | functions are made better level by level, each level waiting for its slowest: `nav_bench`, which grew most, to build, ms | 294 | 255 | not measured | **proven** in the same copy; the same program to the byte on 1, 2 and 6 processors |
| | a check makes the whole program's code and drops it, and the look for what leaves a function runs on one processor: to check a program that prints one line / a million lines, ms | 88 / 4,580 | 31 / 3,420 | not measured | the same |
| C27 | a value of 16 bytes goes to a function as two halves of eight, so a `?i64` whose flag was just written, one byte, is read as eight and waited for: `or_zero(part(xs, i))` / a deque pushed and popped, ns | 5.23 / 6.8 | 0.71 / 1.17 | not measured / 2.56 | **proven** in the same copy |

- **C1.** A function called from several places, small enough but for what it calls once, keeps that call, and may cost 32
  where others may 24, if the call to it is in a loop. A known loop that still holds a call is then not written out turn by
  turn past 100 instructions, or straight code grows eightfold. Eight programs of `examples` grow 1.0% together
  (`nav_bench` 6%, `kit_bench` smaller); their times did not change by more than the noise. What is called once stays a call wherever
  the rest is written in, also through a function between.
- **C2.** The compiler has the format and the types at the call, so each value goes with the function that writes it: one for
  signed and one for unsigned numbers, the same in another base, a float with so many decimals, the shortest `f64` and `f32`,
  `bool`, text. Any other type goes by its description, as now, and only then is that code in the program; so with what
  reads a width and what pads. The format is still read as the program runs. What is written is the same to the byte.
  `write_args`, which takes `reflect.Any`, stays for the two that print a value by its description.
- **C3.** Four things, none of which a program can see:
  - A table of a shipped module is not worked out again in the check of a program that uses it: 35 of the 100 ms. The
    module's own check and tests do that. A constant of the program's own is worked out as before, used or not.
    A tool that is given the checked program to run, as rails' exact engine is, has them all worked out.
  - Windows is asked for the true name of a file once in a load, not each time: 3 ms.
  - The tests of a file that is not the one tested are passed over by their braces, `test fn` and `test use` too: 1.5 ms. One that
    is badly written is left for the parser to refuse, as now.
  - The six comparisons that answer an element at a time (`eq`, `ne`, `lt`, `le`, `gt`, `ge`) move from `std.math` to a small
    `std.cmp`, with `compare`, so that `std.bytes`, and with it all text and all printing, needs no `std.math`: 16 ms more.
    `min` and `max` stay in `math`. 117 calls change, by the converter (*Names*), and 11 files that say `math.compare`.
  - Rust reads its library ready made, where ours is read from its source each time. A build that prints one number: 104 ms
    now, 86 with `std.cmp`; Rust 139, C 171, C++ 2,359.
- **C4.** Until a local's address is first given away nothing else can reach it, so that part of its life is lived in a slot
  of its own, which goes into registers as any other does; it is copied over where the address goes, if that is not in a
  loop that comes back to it. For a local of up to 64 bytes that is read in a loop before. It is what holds every reader of
  bits back. The nine example programs keep their size.
- **C5.** A field a loop reads and writes is held in a register, and written back before a call that is given the record
  and where the loop ends. An item written could be the record itself for all a loop can tell, so it has to be known that it
  is not, and it can be: every function of a program is there to be looked at, and one that only reads and writes through
  what it is given does not keep the address. A record whose address nothing keeps is in no memory, so no address read from
  memory is it. No rule for programs to know. It is not done where every turn makes such a call.
- **C5, of a record that came as a `*T`.** It is held as well where every call there is gives a record nothing else has the
  address of, and gives it once; how large the record is comes from the calls too, so that nothing past its end is read or
  written back. `fn fill(v: *Vec[i64], ..)`: 1.18 to 0.46 ns an item (Rust 1.15 in the same run); records of 24 bytes 1.78 to
  0.77 (1.32); a byte to a `ByteBuf` 1.60 to 0.46 (0.46). It is done where each turn reads a field and what is put round
  the loop is at most twice what is taken out: twelve programs of `examples` grow by 0.16% and are as fast. A test gives one
  record twice, by a kept address, in part and as a whole; with the rule taken out it gives a wrong answer.
- **C5, what a call in a loop may cost.** The limit for one with a rare half goes from 32 to 36, it holds where the function is
  called from one place too, and the words of a record given by value are not counted: the caller wrote them, and does
  not where the function is written in. Nine programs of `examples` are 0.7% larger with all of C5, none slower;
  three of them take 1 to 4% longer to compile, mostly for the code there is more of.
- **C5, in `std`.** A function that makes room now and then is a test and one call, and nothing else, so that it can be
  written in: `Vec.reserve`, `ByteBuf.write_byte`, `Deque.push_back` and `push_front`. The rule for whatever is added.

- **C6.** `pop`, `remove`, `get` and every `?T` of a record are this shape. A record of the frame is taken apart into its
  fields only where every copy is of all of it, and a record or null is filled by a copy of all but its flag. A copy of a
  part is allowed, where it begins and ends between two fields, and two records copied one to the other are cut alike.
  A load nothing reads goes where its block reaches memory by the same address anyway, so a null one still stops the
  program. The eight programs are the size they were with C1.

  What was split so had a cost nothing had noticed: a choice of one byte taken out of "a choice, or null" was copied into a
  place of its own, which stayed in the frame, and the constants it can be were not followed past it. Reading 4,096 letters
  through `parse(c) -> ?Kind` and a `match` went from 0.32 ns a letter to 6.5 with every suite passing. A place of one piece
  that is copied is split like any other now, and a constant is followed through a narrowing: 0.32 again, where Rust takes
  5.5. A test holds it. That is PERFORMANCE 112 as well.
- **C7.** In a loop, a function that calls nothing itself may cost 48 where another may cost 24. `nav_bench` goes from 161 to
  81 ms. That covers every `loop x in it` over an iterator of some size, which had a rule of its own here (C9, dropped): either
  alone is enough for those, both together only made programs larger. With 48 and no C9 twelve programs are 1.5% smaller than
  with 60 and C9, and as fast. An iterator of a program's own, ns an item, today's / with it / Rust: runs of equal numbers 1.10 /
  0.37 / 0.83, the places of a grid 2.17 / 1.05 / 1.59, fields of a line 3.22 / 3.1 / 2.34. What is left there is an address taken (C4).

- **C8.** `d[i] = s[if less { r } else { l }]` is a jump, since what says where to load from is never chosen without one:
  a processor that guesses right starts the load early. Here nothing waits for what is loaded, it is only stored again, so
  it may be chosen. With it a merge has no jump, in `std.sort` and in anybody's.

- **C10.** `Heap.new[Node](alloc, near)` keeps `near` in a field that `pop` calls. The whole program is known, so where
  every record written out and every assignment puts that one function there, a read of the field is `near`, which may then
  be written in; the same for a parameter given one function by every call, and for an interface value that only one
  type ever fills (187): counting 4,096 numbers through one went from 5.70 us to 0.90, where Rust takes 0.20. A field is left alone when its address is
  taken, when a global or foreign code may hold its record, when a pointer to its record is cast to one of another, and
  when it is of a foreign convention. For functions it costs no time to build (750 ms for 753) and 512 bytes over the
  nine programs; for interfaces 6,656 more (0.3%), with none of the nine faster or slower. A function that a table
  names (`let ALL = [Format { reader: gzip_reader }]`) counts as one anybody may call, and what nothing is seen to fill
  counts as anything: without these two, three test files of `kit.compress` crashed. 630 random programs that keep
  functions and interfaces in fields and tables agree with the rule, without it and with `--debug`; the same programs
  find the fault in the compiler that had it. A `Heap` then needs no order in its type, as C++'s and Zig's have.

- **C11.** `mem.unfilled[T]()` is room nobody has filled, and no code: C leaves every local so, Zig says `undefined`, Rust
  `MaybeUninit`, Odin `---`, D `= void`. It is a function of `std` the compiler knows, not a word of the language. With
  `--debug` the room holds a pattern that is easily known, and when compiling, zeros. `std` has 10 arrays of 64 or more
  that it clears first, none where it counts; the kits have 322.
- **C12.** What a `let` of a module holds never changes, and the compiler reads it in place, but only after the copies of
  a function for the function it is given are made. Read once before that, a kept order costs what one written in the call
  does: a merge 5.37 ns for 2.72, `next_permutation` 9.3 for 4.3, a heap from a slice 10.7 for 6.3. The nine programs keep
  their size and their speed.
- **C13.** One rule in place of four names the compiler knows: **a function whose last two parameters are `f: str,
  args: []fmt.Arg` is called as `fmt.print` is**, a method too. The format is checked against the values at the call, and
  the function hands both on: `fmt.write(w, f, args)`. `fmt.print`, `println`, `write` and `format` are then functions as
  any other, `Logger.info(tag, "{} in {} ms", n, ms)` is one more, and so is a program's own. C has it as varargs, checked for
  `printf` alone; Zig, Odin, Go, C# and Python let any function take a format; Rust needs a macro. This is a change of the
  language, if a small one. A list of values made elsewhere is handed on as it stands and not checked again: a place with
  no value left stops the program.
- **C14.** `sort` is written once, for an order that is handed data (*A function and its data*), and the plain one gives it
  the order as the data. So a copy of a function made for the one it is given is made for those handed on through it
  too, and one that does nothing but call what it is given always has its copy, which is gone once it is written in. With it the
  plain sort costs what it did when it was written by itself: 15.8 for 15.7, 39.6 for 39.4.
- **C15.** Where floats fill a register it is halved, three times for eight `f32`, in the order the body in Strata has, so
  the bits are the same. The running totals of a longer one are kept as a row from the first number to the last: written
  one at a time and then read as a row they waited for each other, and 16 numbers took 14 ns for 8. Only arrays of 32 bytes
  go this way. Shorter ones handed on through one more function are copied for it, and `kit.anim`'s way from the model
  to each joint took 6.3 us for 4.5; now nothing in the nine example programs is slower, and its search of poses is 15%
  quicker. A length that is no multiple of eight costs what it did.
- **What the compiler knows by name.** It makes one instruction of `eq` on a row of bytes only for a function of that name
  in `std.math`. Moved to `std.cmp`, `find_byte` took 32 ns for 3.7 and every test passed. So a test of the compiler's asks
  for each name in its table whether `std` has it there.
- **C16.** `TypeInfo` gets one pointer, `start`: a record's bytes as they are when nothing is said, then a byte for each field, 1
  where it has a default. The compiler writes them only into a program that can come to a function that reads `start`; in
  any other a description is 8 bytes longer and no more. A default that takes running a function counts as none.
- **C17.** `[]` where a `[]T` is wanted is one of no items. Anywhere else it is an error, as it is now, for there is nothing to say
  what it is a list of. It is the one way to write an empty slice in `std` and the kits; `mem.view` is for a pointer and a count.
  (Allowed by the user, 2026-12-27.)
- **C18.** The check of what leaves a function (`src/escape.rs`) keeps a record's fields apart in a local and in what a call
  gives. It does so in a parameter as well, and in a `?T` and an `if` that is a value.
- **C19.** Late, in a block that has both, the remainder becomes `n - n / d * d`, whichever stands first, and also where `n` is
  written by the division itself, as in `n = n / 10`. 10,000 random functions with divisions and remainders of every width, the numbers
  rewritten between them, give the same with it, without it and in `--debug`.
- **C20.** A pass works backwards through a function, loops as well, for how many low bits of each number anybody reads, and
  leaves out the cut where the bits it takes off are read by nobody. A rotation by a known amount is `rorx`, which writes to another
  register, and `~a & b` is one instruction also where `a` is written more than once.
- **C21.** An array of numbers cast to narrower ones is worked by rows, as the cast to wider ones is.
- **C22.** A fence that orders all is `lock or dword ptr [rsp], 0`, as LLVM writes it. `mfence` also orders stores that go round the
  caches, of which the compiler makes none.
- **C23.** What goes up with the count has a row of its own (`src/turns.rs`): made once for the first turns, and moved on by
  what a row's worth of turns adds. Another that goes up by as much is that row and a number. The least and the most the count can
  be are known where the loop's ends are, which is what lets it be made a float by rows.
- **C24.** Where both factors are known to have 32 bits, `vpmuludq` or `vpmuldq` is the whole product. Where one is, it takes two
  of them; where neither is, three. The loop still has to come out cheaper than one at a time. What is left to C and Rust in
  such sums is that they keep several totals side by side.
- **C25.** `share_slots` in `src/codegen/emit.rs` takes a row's load or store for an address that gets away. It is one as any other
  is. C23 needs this: without it, 2,000 small arrays in one function took 48 KB of its frame.
- **C26.** A function is made better as soon as those it leads to are done, the one with the longest way still to go first, not when
  a whole level is; the look for what leaves a function goes the same way, and what C5 and C10 ask of every function is asked side by side. `check`
  stops once the program is found good, and makes no code.
- **C27.** A half that is one number and room left over crosses as that number, at its own width, and as a float where it is one: the
  byte that says whether a `?T` is there, the `i32` of a record of an `i64` and an `i32`. A half of two numbers goes as eight bytes, as now.
- **What a program that does not ask for a thing pays.** The integration tests hold the size of the crash report to a number
  of bytes. `trace.here`, written into it, made every program 192 bytes larger; beside it, sharing only what reads the
  table, it costs the others nothing.

**All of it together**, compiler, `std` and kits as designed beside today's, each compiler built as it ships: 3,250 lines more in
`src/` and 380 fewer, of 85,247, its trial switches included.

| | today | as designed |
|---|---:|---:|
| check a million lines / a program that prints a line, ms | 4,618 / 89 | 3,390 / 31 |
| build a million lines / the same program, ms | 14,442 / 70 | 13,863 / 50 |
| twelve programs of `examples`, all their bytes / ms to build them | 1,679,360 / 3,448 | 1,596,416 / 2,637 |
| to run, ms: `nav_bench` / `anim_bench` / `text_layout_bench` | 188 / 4,493 / 466 | 107 / 4,150 / 438 |

`hashmap`, `self_full_compiler`, `physics_bench`, `camera_bench`, `openpbr_bench` and `kit_bench` run as fast as they did or a little
faster. Larger than today are `vec_and_sort` (18.5 KB to 24: the new sort, for two orders), `nav_bench` (8%), `self_full_compiler` (6%),
`anim_bench` (5%) and `hello` (half a KB). None takes longer to build. The tests that hold the hard parts, to be written
with them: one record given twice, by a kept address and in part (C5); an array of 16 bytes given to a function that runs when
compiling (C27; `tests/arrays_in_registers.str` found it); a `threadlocal` after a test, and a `test use` of a module that is not there (C3).

M458 (a type argument told by the type that is wanted) and M459 (what a generic function hides) are on the roadmap already.
M458 is built first, since it shortens lines the names below touch as well.

## What is open in PERFORMANCE.md

The items that touch `std` are worked out here, and are closed when the milestone that has them is built. One stays there only
if it cannot be done, with the reason.

| items | what | where |
|---|---|---|
| 154, 172, 179, 183, 189, 190, 194, 195 | the compiler | C3, C4, C23, C4, C5 with C1, C2, C6, C24 |
| 112 | a small choice or null given back in registers goes by the frame | C6, with one step more: 6.5 ns to 0.32 |
| 16, 19, 31, 191, 192 | UTF-8, `next_range`, `now_ns`, sorting, numbers from text | the table of speed |
| 13, 18 | `push_i64_padded` and `Logger.log` make a `StringBuilder` for each number or line | `num.format_int`, which writes into the caller's room; C13, for the log |
| 169, 170 | `transpose`; `sum` and `dot` | C15 |
| 158 | `sin_cos` works out the angle twice | the table of speed: once, then both sums, to the bit of each alone |
| 114 | `atan`, `tanh`, `tan`, `sinh`, `log1p` take up to 2.6 times as long as C's | closed: it is what being right costs. Of 12,000 arguments held against 40 digits, ours miss the nearest double in 0.03% or fewer (`tan` 2.9%), C's in 3 to 17%. A `tan` in 9.2 ns for 13.7 was tried: up to 1.05 units off, where 1 is promised |
| 187 | an interface value has no copy made for its type | C10, where one type is all that is ever given; with two, a bound stays the way |
| 10 | the heap of a `--debug` build | 32 bytes at a time: the table of speed |
| 193 | patterns | `std.regex`: 160 letters in 0.05 ms for 9,457 |
| 188 | an allocator of our own | tried, no program faster: closed as not worth it |

## Speed

Beside Rust 1.95's library, ns an item, both for x86-64-v3. "Tried" gives right answers and is not finished.

| | now | Rust | tried |
|---|---:|---:|---:|
| sort 1,000,000 `i64`, random | 65.0 | 14.7 | 20.6 |
| sort 1,000,000 `f64`, random, by `compare`, which has a place for every value | 115.7 | 25.5, `total_cmp` | 42.6, with *An order of floats* |
| the `i64`, in order already | 11.4 | 0.45 | 0.55 |
| the same, 16 different values | 11.2 | 3.3 | 3.6 |
| sort 1,000,000 records of 32 bytes | 81.4 | 35.9 | 63.8 |
| sort 16 `i64` | 13.0 | 6.2 | 8.9 |
| sort 200,000 texts | 156 | 109 | 109 |
| stable sort, 1,000,000 `i64` / records | 65.5 / 93.9 | 24.4 / 64.4 | 35.9 / 84.6 |
| read an `i64` from text: any / up to 9,999 | 92 / 38 | 18.3 / 4.7 | 18.4 / 7.4 |
| `num.format_f64`, 100,000 numbers of 15 to 17 digits / `format_int`, 7 digits | 53.3 / 4.9 | ryu 28.9, zmij 17.7, Rust's own `{}` 112.6 | 26.6 / 4.1 |
| read a whole number of a given base: 5 / 19 digits, 6 / 16 hexadecimal | 9.3 / 25.7, 28.9 / 74.8 | 4.9 / 19.3, 8.0 / 17.9 | 7.4 / 24.3, 11.7 / 22.0 |
| write an `i64` as text, by itself | 11.6 | 14.8 | 7.7: eight digits at a time |
| read an `f64` from text: shortest / three decimals | 52 / 29 | 23.5 / 12.9 | 27.7 / 14.3 |
| take from a heap of 100,000 | 92.8 | 41.8 | 51.5, with C10 |
| walk a deque | 1.13 | 0.47 | 0.53, with C7 and no change to it |
| `Once`, when it is done | 4.0 | 1.17 | 0.70 |
| UTF-8 a KB, check it: mixed / German / Japanese | 1,894 / 672 / 1,474 | 722 / 385 / 466 | 826 / 534 / 543 |
| the same, walk it | 2,871 / 4,088 / 1,856 | 507 / 465 / 388, which checks nothing | 1,170 / 640 / 1,530, with C7 |
| the same, to UTF-16 | 3,638 / 4,932 / 2,735 | 1,134 / 1,230 / 698 | 1,861 / 1,779 / 1,172 |
| copy 12 / 63 / 1,000 / 65,536 bytes | 4.2 / 6.8 / 22 / 1,985 | C 1.6 / 3.0 / 12.2 / 1,325 | 2.3 / 3.7 / 14 to 16 / 1,360 |
| a line of 40 bytes from a buffered reader | 24.6 | 27 into one `String`, 84 each its own | 15, each its own in an arena |
| twelve bytes from a buffered reader | none | 2.0 | 4.6 |
| the middle one of 1,000,000 `i64`, `sort.select_nth` | none | 1.34; C++ 7.4 | 1.34 |
| `algo.partition` of as many | none | C++ 2.84 | 0.71 |
| `sort.merge` of two halves, `i64` / records of 24 bytes | none | C++ 3.3 / 3.85 | 2.73 / 3.93 |
| `algo.next_permutation`, ten numbers | none | C++ 3.05 | 3.9 |
| `Heap.from` 1,000,000 `i64`, its copy included | none | 5.40 | 6.3 |
| `Deque.extend` by 100 and 100 taken | none | 0.79 | 1.50 |
| `BitSet.insert`, whether it was clear | gives nothing | 0.81, by hand | 1.39 |
| `fs.info` / `File.read_at` of 64 bytes, us | `modified` 20.5 / none | 23.4 / 2.2 | 20.1 / 2.2 |
| `env.all`, 106 variables, us | none | 40 | 26 |
| `str.words` / `split_any`, a KB | none | 834, ASCII's white space only; 1,303 / 915 | 1,380 / 649 |
| `str.split_once` | none | 13.2 | 5.4 |
| `Rng.next_normal` | none | C++ 11.0 | 3.6 |
| `Barrier`, a turn of 2 / 4 / 6 threads | none | 225 / 1,066 / 3,114; C++ 174 / 641 / 16,718 | 102 / 210 / 281 |
| `DateTime.format` / `date.parse`, `YYYY-MM-DD HH:mm:ss` | none | C 297 / C++ 1,004 | 286 / 106 |
| a line of a log: written / below the level asked for | 903 / 476 | 242, by hand / none | 202 / 12, with C13 |
| `{:e}` / `{:.3e}` | none | 85 / 91; C 238 | 103 / 206 |
| `sort.sort_with`, 10,000 numbers by a table of `i64` | by hand | 22.8, a closure | 19.8, with C14 |
| `math.sin_cos`, `f64` / `f32` | 13.9 / 7.9 | C 11.0 / 9.9, its two functions | 9.3 / 6.5 |
| `str.count` of a newline / of three letters in 64 KB, us | none | 12.5 / 18.4; a filter of bytes 5.2 | 1.2 / 16.0 |
| the checking heap of `--debug`, a block made and freed: 48 bytes / 1 KB / 64 KB | 149 / 1,790 / 107,000 | C's debug heap, 147 / 161 / 2,410, which does not look for a write after a free | 109 / 245 / 10,600 |
| `trace.here`, five calls deep, us | none | 492, which reads the lines from the `.pdb` | 1.7: names in release, lines with `--debug` |
| `time.now_ns` | 37.2 | 39.0; C++ 13.5 | 13.3: how fast the counter runs is asked once |
| `Rng.next_range` | 7.60 | C++ 2.27 | 2.63: a multiplication for the division, as fair as before; a seed then gives other numbers than now |
| `Semaphore`, taken and given back with nobody waiting | 23.5 | C++ 11.4 | 13.0: no lock while there are any |
| the same, four threads, two at a time, 100 steps of work inside and out | 238 to 343 | C++ 128 to 138 | 163 to 187 |
| the same with no work at all | 38 | C++ 96 to 108 | 60 to 91: the one case that loses, as C++'s does |
| 7 bits from a `BitReader` / to a `BitWriter` | 4.96 / 4.81 | 0.59 / 1.42, by hand | 1.66 / 3.8: eight bytes at a time, and C5 |
| channel with room for 256, an item: one thread to another / three to one | 61 to 72 / 76 to 91 | 22 to 31 / 23 to 28 | 21 to 22 / 23 |
| the same with room for 8 | 197 to 209 / 261 to 288 | 25 to 63 / 38 to 58 | 58 to 61 / 60 to 61 |
| 8 to 23 numbers put in a list and read: `Vec` / `FixedVec` | 188 / by hand 17.4 | 229 / 23.6 | `FixedVec` 19.4, with C11 |

The sorts are finished in a copy of `std` and tested: an order made to defeat them still ends in a heap sort, items over 128
bytes are put in one by one, and where `cmp` is no order every item is still there once. They need C8.

**An order of floats.** `compare` puts `-0.0` before `0.0` and every NaN last, as one, by branches a sort guesses wrong. The same order
is that of a whole number: the bits, all but the sign turned over where that is set, and past everything for a NaN. 3,000,000 pairs of raw
bits, NaNs, zeros and infinities among them, stand as they did, as `f64` and as `f32`.

Numbers from text are finished and tested too: what is nothing but digits, or digits and a point, is read straight, and
anything else by the rule as it was. 1,500,000 texts at the edge of what is allowed read the same by the old and the new.

Floats as text are finished and tested: Zverovich's Żmij, one multiplication by the table that is there for reading, for Ryu's
three and its loop; a program that prints a float is 1.5 KB smaller. All 2,147,483,648 positive `f32`, 480,000,000 `f64`
and the 2,000,000 hardest, found by continued fractions for each exponent, give the text Ryu gives; with one constant changed by 6 in
2^63, two of the hardest did not.

UTF-8 is finished and tested too. 4,000,000 short texts of bytes at
the edge of what is allowed give the same by the old and the new, the reason for an error too. A check of 32 bytes at once,
as simdjson does it, would take a look into a table of sixteen by each byte of a row, which nothing in Strata reaches yet.

Left alone, being level or ahead: `split`, `lines`, `replace`, `to_upper`, `Vec` but for `push`, locks many threads want,
whole files, the searches of `algo`. Finding a key in a `HashMap` takes twice Rust's time, the
price of keeping the order keys were put in, which was decided for the maps. An allocator of `std`'s own made no program
faster (188).

## Names

SPEC.md's paragraph stands: no second names, no prefixes, the same operation called the same everywhere. All 1,116 public
functions were gone over by a script. These rules are added to that paragraph:

1. **Making.** `new(alloc)` for what grows, with `with_capacity(alloc, n)` beside it; `new(alloc, n)` only for what never
   grows. An order comes before the size.
2. **Size and contents.** Every collection has `len()`, `Vec` keeping its field; `slice()` gives items or bytes, `as_str()`
   text.
3. **No room.** `push` onto what does not grow gives `bool`. An error only where there is more to tell apart, as in a
   channel that may be full or closed.
4. **Sets.** `insert` and `remove` say whether anything changed.
5. **Waiting at most so long.** The plain verb and `_within`, the limit last, `limit_ms: i64`.
6. **Order.** `compare`. Whether two are the same is `==` where `==` can tell.
7. **Bytes and text to anything.** `write_str`, `write_byte`, `write_some`. `push` is for a collection's items.
8. **Taking away** is `remove`; giving memory back is `free`; ending the use of something of Windows is `close`.
9. **The allocator** comes first in what makes a collection, in `mem` and before a format; last anywhere else.
10. **A name says what, not how:** `sort.sort`, not `quicksort`, which it is about to stop being.

Names every C programmer has in their fingers stay as they are: `mkdir`, `rmdir`, `cwd`, `sqrt`, `pow`.

| now | then |
|---|---|
| `sort.quicksort` | `sort.sort`, beside `sort.stable` |
| `ByteBuf.new(a, n)`, `bin.Writer.new(a, n)` | `new(a)`, `with_capacity(a, n)` |
| `ByteBuf.peek`, `bin.Writer.bytes`, `BitWriter.bytes`, `MmapView.bytes` | `slice` |
| `ByteBuf.peek_str` | `as_str` |
| `RingBuf.push -> i64 ! RingErr` | `-> bool`, as `Spsc.push` |
| `BitSet.insert`, `remove` give nothing, and are silent past the end | `bool`; past the end stops the program, as in `Vec.insert` |
| `BitSet.iter`, `Deque.iter`, `RingBuf.iter` | `items`, as the other sets |
| `Thread.join_ms`, `Cond.wait_ms`, `Event.wait_ms`, `Semaphore.acquire_ms`, `Child.wait_for`, `Iocp.wait` | `join_within`, `wait_within`, `wait_within`, `acquire_within`, `wait_within`, `wait_within` |
| `Iocp.wait(p, INFINITE_MS)` | `wait(p)`; the constant goes |
| `sys.wait_interrupt(limit)` | `wait_interrupt_within` |
| `term.read_key_within(ms: u32)`, `time.sleep_ms(ms: u32)`, and the limits above | `i64`, as every other time: most callers had one and cast it, some after clamping it to what `u32` holds |
| `U128.cmp`, `I128.cmp`; their `eq` | `compare`; `==` |
| `StringBuilder.push_str`, `push_byte`, `push_repeat` | `write_str`, `write_byte`, `write_repeat` |
| its `push_i64`, `push_f64`, `push_bool`, `push_hex`, `push_i64_padded`, `push_str_padded` | `fmt.write` with a format |
| `ByteBuf.write` | `write_some`, which it has too |
| `ByteBuf.read` | `read_some`, which makes it an `io.Reader` |
| `Pipe.write_bytes`, `read_bytes` | `write`, `read`, as a `File`'s; `read_str`, which only its own tests call, goes |
| `fs.delete_file`, `remove_dir_all` | `remove_file`, `rmdir_all` |
| `utf8.codepoint_count`, `encode_cp` | `code_point_count`, `encode` |
| `str.parse_i64`, `parse_literal_i64`, `parse_hex` | `num.parse_int` for what a person writes, which also takes `0x1F` and `1_000`; `num.parse_int_base(s, base)`, a sign and digits of that base and nothing else, for a file format or a protocol |
| `str.split_byte` | `str.split` |
| `cli.parse_env(a, flags)`, `parse_slice` | `cli.parse_env(flags, a)`, `cli.parse(args, flags, a)` |
| `Mutex.init` | `Mutex {}`, as `RwLock` and `Cond` |
| `mem.heap_alloc`, `heap_realloc`, `heap_free` | `mem.heap`. What `heap_free` saw to, that a view of nothing may be given back, is a promise of `Allocator` then: 0 bytes are never an allocation, asked for or given back, as in Zig and Rust: 3 ns, where the heap took 42 (Rust 1.1) |
| `time.now_ticks`, `ticks_per_sec`, `ticks_to_ns`, `elapsed_us`, `elapsed_ms`, `elapsed_ns` | `now_ns` and a `Stopwatch` |
| `fmt.write_struct_info`, `write_struct_info_bounded`, `write_type_info`, `write_type_summary`, `write_field_line`, `write_bounded`, `io.write_float` | gone: they showed off descriptions before `{}` wrote any type, and only the compiler's tests call them |

**Proven** in a copy of everything, by a converter that asks the checker which function each call is, so that `ByteBuf.peek` is
told from `RingBuf.peek`: 1,090 uses in 1,660 files, 92 of them by hand, and the programs in the compiler's own tests. The
old names are gone from that `std`, so one missed would not compile. `tests` and `std`, the kits and the integration
tests all pass. A program grows by 1 KB at most, where `push_i64` was all it wrote with.

**Rails** builds programs with its own copies of `fs`, `mem`, `mmap`, `pipe`, `proc` and `sync`, and its tests check that they
offer what `std`'s do: each milestone that changes one of the six changes its copy. **Proven** in the copy, for the whole of this
design: a three-way merge (`git merge-file`, `std` before and after, with the tests cut off) leaves 18 places to do by hand.

- `std.sync` is not itself looked at for races, so what no longer takes a lock says to rails what it hands on: `Once`,
  `Semaphore`, `Barrier`. Four sound programs of these and `WaitGroup` are clean, and a race beside them is found, by both engines.
- The exact engine answers Windows' functions itself, and learned what the new `std` asks: what an open file is and where a
  link leads, making a link, a folder opened to be asked, a link's tag in a listing, a thread's name, every variable of the
  environment, and the time zones.
  In an isolated run the time is UTC and no link is made. A zone by its world name needs `icu.dll`, and ends such a run as
  not checked.
- It runs what was checked, and so found the tables of `std` all zeros (C3): `check_with_inputs` works out every one.
- `mem.unfilled` leaves the memory unwritten there, so what is read before it is filled is found. The compiled
  engine keeps account of the heap only, and sees the pattern.

`io.print_i64` and `println_i64` stay, for a program that prints a number without `std.fmt`, until C2 makes them needless.

## From the kits

Each moves with its tests, takes the names above, and is gone from the kit: nothing has two homes. The kits, `examples` and
`tests` that import it are changed in the same step.

| from | to | why |
|---|---|---|
| `crypto.ct` | `bytes.eq_constant_time`, beside `bytes.compare` | safe only while the compiler puts in no early way out; a test of the compiler reads the code it makes |
| `crypto.sha2`, `crypto.hmac` | `std.sha2`, `std.hmac` | 10 of 15 |
| `data.codec`: hex, base64 and base64url | `std.hex`, `std.base64` | 12 of 15; base32 and base58 stay in the kit. *Hashes and bytes as text*, below |
| `data.json` | `std.json` | 10 of 15; see *Records* |
| `net.url` | `std.url` | 11 of 15; *URLs and UUIDs*, below |
| `text.uuid` | `std.uuid` | 8 of 15 |
| `time.zone` | `std.zone` | 13 of 15, C and C++ among them |
| `math.number.complex`, all but `ln_gamma` | `std.complex` | 10 or so, C and C++ among them; *Threads and numbers*, below |
| `math.special`, all but `owen_t` | `std.special` | `erf` and `tgamma` are in C's `math.h`; a module of its own, so that `std.math` is no longer to check |
| `jobs.pool` | `std.jobs`, its `WaitGroup` to `std.sync` | its room for each thread leans on `threadlocal`; 12 of 15 have tasks or a pool; Go, Java, C# and C++ have the group beside the locks |
| `ds.workdeque` | `std.workdeque`, beside `std.spsc` | it leans on the order memory is written in |
| `ds.mpmc` | nowhere: it goes | `Chan` is such a ring now and does the same with `try_send` and `try_recv`, and four times as fast |
| `ds.flags` | `std.flags` | it leans on how a choice is numbered; about 10 of 15 |

### Threads and numbers

Six threads, beside `rayon`, `crossbeam`, `num-complex` and `libm`, and Microsoft's C:

| | the kit's | moved | Rust | C |
|---|---:|---:|---:|---:|
| a million cells filled, each by a call, us | 39,140 | 208 to 253 | 107 to 173 | |
| the same by ranges (`each_range`), us | | 89 to 124 | | |
| 4,000 items of 4 us / of 0 to 12 us, us | 2,822 / 4,273 | 2,809 / 4,260 | 2,801 / 4,201 | |
| `each` of 64 items that do nothing, us | 4.5 | 5.4 to 6.3 | 4.7 to 6.5 | |
| 20,000 jobs submitted and waited for, ns each | 129 | 130 | 278 | |
| three threads to three through a queue, ns an item | 84 | 13 to 23, `Chan` | 13 to 14 | |
| `a / b` of complex numbers, ns | 21.1 | 4.8 | 1.2, which overflows | |
| their `sqrt`, `exp`, `ln`, `pow`, `asin`, ns | the same | 28, 15, 29, 62, 101 | 45, 16, 35, 64, 78 | |
| `erf`, `erfc`, `gamma`, `lgamma`, ns | the same | 12, 13, 28, 14 | 15, 17, 81, 11 | 7, 14, 36, 106 |
| `normal_quantile`, ns | 110 | 45 | | |

- `pool.each(n, body, &x)` calls `body(i, &x)`, and `pool.each_range(n, body, &x)` calls `body(from, to, &x)` for items that cost next to
  nothing. The function and what it works on have types, as `stack.run` has them. The kit's took items one at a time, three writes all threads
  share for each; a thread now takes a fourth of its share of what is left, and at least a 64th of its share of all.
- `pool.submit(run, &x, &group)` counts the job into the group itself. Forgotten by hand, the wait came back too soon.
- `jobs.Scratch.begin()` for room that is given back when the scope ends.
- `WorkDeque[T]` of whole numbers or pointers, not of `u64` alone; its two ends are on cache lines of their own.
- `Flags[T]` has the names the other sets have: `insert`, `remove` (each says whether it changed anything), `contains`, `union`,
  `intersect`, `difference`, `complement`, `is_subset`, `is_empty`, `items`; and `Flags.none`, `all`, `of`, and `format` and `parse`.
- A complex division is worked out as it is written where no product can run out of range, else by powers of two as before. The bits
  are the same but where one part is some 1e19 times below the other.
- `erf_inv`, `erfc_inv` and `normal_quantile` take one step of Halley's where they took three of Newton's. Against 45 digits their worst
  is 1.6, 1.8 and 2.9 ulp, and was 2.3, 2.2 and 2.8; SciPy's is 2.1, 4.7 and 3.3.
- `owen_t` and the `ln_gamma` of complex numbers stay, in `kit.math.special`.

### Hashes and bytes as text

Beside Rust's crates `hex`, `base64` and `sha2`, and OpenSSL from Python:

| | the kit's | moved | Rust | OpenSSL |
|---|---:|---:|---:|---:|
| bytes to hexadecimal / back, GB/s | 0.84 / 0.13 | 11 / 7.7 | 0.24 / 0.12 | |
| bytes to base64 / back, GB/s | 1.10 / 0.13 | 2.6 / 4.1 | 1.65 / 1.71 | |
| the same of 32 bytes, ns | 34 / 119 | 17 / 33 | 83 / 78 | |
| SHA-256 / SHA-512, GB/s | 0.188 / 0.385 | 0.33 / 0.51 | 0.349 / 0.602 | 0.581 / 0.875 |
| SHA-256 of 32 bytes, ns | 368 | 222 | 194 | |
| a turn of PBKDF2, ns | | 455 | | 657 |

This processor has no instructions for SHA. Where there are some, Rust's crate and OpenSSL use them and are several times as fast;
`std.sha2` does not, since a program is made for x86-64-v3, which has none.

- `hex.encode`, `decode`, and `encode_into`, `decode_into` for room of one's own. `base64.encode`, `decode`, and `encode_url`,
  `decode_url` for the other alphabet. No zero byte after what they give.
- `decode` wants base64 filled up with `=`; `decode_url` takes it either way. Bits set after the last byte are refused, as Rust does.
- `Sha256`, `Sha384` (new) and `Sha512`, each with `new`, `update` and `finish`; `sha256(data)` in one call. A digest is a plain
  `[32]u8`, `[48]u8` or `[64]u8`, so that `==`, a slice and a map's key need nothing more, and text of it is `hex.encode(d[..], alloc)`.
  `finish` leaves the hash as it was, so that more may follow; `std.hash` does it so.
- 9,000,000 random texts of base64 and hexadecimal, right and wrong, are read or refused as Rust's crates do; the hashes of every length
  to 300 are OpenSSL's.
- `HmacSha256` and `HmacSha512` the same way. `pbkdf2_sha256` fills the caller's room.
- `bytes.eq_constant_time`: 32 bytes at a time, and the only jump in its code but for the loop's is on the two lengths. A test of the
  compiler counts them.

### URLs and UUIDs

| ns | the kit's | moved | Rust | Python |
|---|---:|---:|---:|---:|
| take a URL of 73 letters apart | | 94 | 442, the crate `url` | |
| work out `../other/page?x=1` from another / and write it | none | 161 | 349 | 6,855 |
| percent-encode / decode, GB/s | 0.43 / 1.10 | 0.78 / 1.60 | 0.42 / 1.14 | |
| a UUID to text / back | 32 / 51 | 14.5 / 19 | 8.2 / 14.9 | |
| a random one from the system | | 54 | | 1,172 |

Rust's crate does more in that time: it is a browser's reading of a URL, which rewrites it. `std.url` is RFC 3986's, which leaves it as
it stands, as Go's and Python's do: `parse` gives views, and `format` gives back what was read, to the byte.

- A part that is not there is null and one that is there and empty is `""`: `user`, `host`, `port`, `query`, `fragment`. `host` is
  without the brackets of an IPv6 address, as `net.dial` wants it. A space or a control character is refused (so that no line's end gets into a
  request), and a host with a character no host has.
- `base.resolve("../c", alloc)`: 165,439 random pairs come out as the RFC's own pseudo-code has them. The kit has none of this.
- `decode` for a path and `decode_query` for a query, where `+` is a space (bug 793: the kit does it everywhere). An escape that is none
  stays as it is, as in a browser and in Python. `encode`, `encode_path`, `encode_query` of pairs; `pairs` walks a query and
  `query_get` finds one key, its escapes read.
- `uuid.v4()` from the system, `v4_from(&rng)` for the same ones on every run, `v7()`, whose order is that of time; `parse`, `format`,
  `version`; `==`.

### Time zones

Beside Microsoft's C++ (`std::chrono`), its C (`localtime_s`, which knows only the machine's own zone) and Node (`Date`, the same, and
`Intl`):

| | the kit's | moved | C++ | C | Node |
|---|---:|---:|---:|---:|---:|
| a moment read on a zone's clocks, ns | 4,700 | 90 | 3,284 | 46 | 300 / 850 |
| a reading turned into UTC, ns | 6,100 | 206 | 11,133 | | |
| a zone by its name in Windows / in the world's list, us | 41,000 / none | 34 / 123 | | | |
| the first by the world's list, ms | | 1.2 | 3.2 | | |

- `zone.local()`, `zone.named("Europe/Vienna")`, which takes Windows' own names too, `zone.fixed(minutes)`, `zone.now()`. A `Zone` is a plain
  value with every rule in it; nothing about it can fail afterwards, where the kit gave an error for a year before 1601.
- Windows' rules are read once, from the registry, and the rest is arithmetic. 846,000 moments from 1970 to 2045, half of them
  within a second of a change, in all of Windows' 141 zones, come out as `SystemTimeToTzSpecificLocalTimeEx` has them. 35,478 readings, most
  within hours of a change, 1,506 of them twice and 1,354 never there, come out as trying every offset does.
- Names of the world's list are looked up by Windows' ICU, loaded when the first is asked for. Its own rules are not used: those of
  Windows 10 are of 2021, an hour off today in Mexico, Iran, Egypt and Samoa. Four names newer than its list are in the module.
- What Windows does not know stays unknown: before a zone's first year of rules, some time from 2003 on, the oldest apply. Against ICU's
  history 24% of the weeks from 1970 to 1987 are wrong, 7% of those to 2000, 0.7% of those to 2007. To have them right takes the world's
  own tables in the program, and somebody to renew them; that is for a kit.
- `from_local` says whether a reading is there once, twice or never; `.moment()` is for whoever wants one, chosen as Java, Python
  and JavaScript do.
- `Local.format_iso8601` writes `2024-07-01T14:00:00+02:00`, and `date.parse_iso8601` reads an offset, where it refused all but `Z`.

Staying in kits: `kit.compress`; HTTP, which only reads and builds messages, until there is a client; CSV, 7 of 15; the
ciphers, which use the constant-time tools; `kit.jobs.runtime` and `parallel`; big whole numbers; all else.

## New

| where | what |
|---|---|
| `vec` | `FixedVec[T, N]`, a list in place that never grows: 69 of our files have an array and a count by hand |
| `Vec` | `first`, `get_ptr`, `remove_range`, `insert_slice` |
| `Deque` | `reserve`, `capacity`, `extend`, `get_ptr` |
| `Heap` | `with_capacity`, `reserve`, `clear`, `slice`, `from` a slice at once |
| `BitSet` | `eq`, `is_subset`, `resize`, as `Vec` has it |
| `algo` | `partition`, `next_permutation` |
| `sort` | `select_nth`, `merge`: they part and merge as the sorts do, whose code is there |
| `io` | `Bytes`, a `Reader` over `[]u8`; `copy(from, to, buf)`; `Lines`, which has all a buffered reader needs but its name, becomes `BufferedReader`, with `read_some` and `read_exact` beside `read_line`, and `Buffered` `BufferedWriter` |
| `num` | `format_int(n, out)`, any whole number at the end of a buffer the caller has, as `format_f64` is for floats; `parse_int_base(s, base)`; for a reader of a format of its own, `digits_prefix(s, before)`, eight digits at a time, and `float_of[T](digits, exp)`, `digits * 10^exp` as the nearest float |
| `str`, `bytes` | `split_once`, `split_any`, `words`, `copy`; `count` of one text in another, where only a byte could be counted |
| `fs` | `info(path)`: size, times, kind, read only, whether it is a link, in one question to Windows and without shutting anybody out; it follows links, which `modified` does not now and `file_size` does at the price of `Busy` (788, 789): both ask `info` then. `File.read_at`, `write_at`. `symlink(to, at)`, `read_link`. `temp_file(ending, arena)`, open to write and read, and `temp_folder(arena)` |
| `env` | `all`: every variable, a name and a value |
| `date` | `format(dt, pattern)`, `parse(s, pattern)`: the pattern written as a date is, `YYYY-MM-DD HH:mm`, with names (`dddd D MMMM`), hours of twelve, and what is in brackets as it stands |
| `term` | `read_key`, `read_key_within`: a key with what was held, AltGr and characters beyond 16 bits as what they write. `Style` with `write_style` and `write_styled`: 16 colours, 256 or any, bold and the like; `move_cursor`, `clear`, `clear_line`, `show_cursor`, `use_own_screen`. All of it is text to any `Writer`, so it stays in its order. `wants_color`: a console, and no `NO_COLOR`. `set_color`, `reset_color` and `print_colored`, which nothing uses, go |
| `fmt` | `{:+}`; `{:e}` as Rust and Zig write it, `1.5e3`, and `{:.2e}`: 599,500 texts beside Rust's agree, but for 109 where two are as short and as near; a `reflect.Any` is written as what it is |
| `log` | entries with a format, as `fmt.print` (C13), nothing made where the level is off, and one write a line |
| `trace` | `here(room) -> str`: the calls that led to a place, as a crash shows them, into room it is given, since `std.mem` itself uses `trace` |
| `rand` | `next_normal`, `choice` |
| `sync` | `Barrier`; `set_thread_name`, `thread_name` |
| `clip` | trying again for a moment while another program has the clipboard open |

All of it is written and tested in a copy of `std`. Of
`symlink` only the refusal is tested: the machine they were written on lets no user make one.

Reading numbers from bytes in either order is there already, in `bin`.

## Records

`std.reflect` reads any value and wrote none. It has the other half now, built in the copy: `Any.set_int`, `set_uint`,
`set_float`, `set_bool`, `set_text`, `set_slice`, `set_null`, `fill` (an optional, giving what is to be written),
`set_variant`, `start` (every default in its place) and `has_default`, `reflect.set_bit_field`, and the look-ups by name,
`TypeInfo.variant_named` and `reflect.field_named`. Each says no, and does nothing, where the kind is another or a number
does not fit. `start` rests on C16.

There is no shared walk over records within records, as this design had it. The nine modules of the kits that go through a
record's fields (`audio.text`, `audio.param`, `audio.mixer.desk`, `anim.file.sanim`, `anim.graph`, `anim.setup`,
`camera.settings`, `compress.rows`, `text.template`) each do it in the order of a text of their own, and the walk is that
text's grammar. What they have in common is the writing of a value at an address, and that is what the setters are.
`audio.text` and `anim.setup` are on them, their tests and their users' passing, and so is the one store of `audio.param`;
`anim.setup` cut a number that did not fit (BUGS 792), and says so now. `camera.settings` was tried and stays by hand: the same
to the bit, but 148 ns for 80, each frame. The rest store no single values: they read, or lay out bytes of their own.

**`std.json`** is the first to use it, and is built: `json.read[T](text, arena)`, `json.read_over(&x, text, arena)` for settings
over the usual ones, `json.write(w, x)`, `json.format(alloc, x)`, a `Writer` for a part at a time, with lines if wanted,
and the tree, `json.Value` with `parse`, `get`, `items`, `as_str` and the like, for what has no type. A tree may be a field of
a record. A field that is not there keeps its default, a `?T` is null, any other is an error; an error says what, where and at
which field, and `say` gives it a line and a column. A choice is `"Name"`, or `{"Name": ..}` with what it holds.

| 6.3 MB of 20,000 records; 4.2 MB of 200,000 floats; ms | `std.json` | serde_json 1.0.154 | Node 24 |
|---|---|---|---|
| records read into their type / written | 18.4 / 12.4 | 18.4 / 8.2 | |
| records read as a tree / written | 15.8 / 15.4 | 57.9 / 12.2 | 27.6 / 24.7 |
| floats read into their type / written | 10.6 / 7.9 | 7.3 / 4.4 | |
| floats read as a tree / written | 11.0 / 7.7 | 18.6 / 6.8 | 16.1 / 23.3 |
| the first type read and written adds / each further one, KB | 49 / 1.5 | 65 / 4.8, built for size | |

Nothing is made for a type but its description, where serde writes code for each: that is the 1.5 KB, and the third by which it
writes faster. 40,000 texts, most of them damaged, get from `json.parse` what Python's `json` gives, value for value, refusals
too, but for what is stricter here on purpose: half of a surrogate pair, `NaN`, and a number no `f64` holds. `kit.data.json`
goes with M478.

Its four users are moved over in the copy: `model.gltf`, `model.glb`, `model.vrm` and `crypto.jwt`. That showed what `std.json`
lacked: a value given as itself and not by address, `Writer.raw` for text that is JSON already, and `json.members`, an object's
names with their values. 124 GLB files give the same models as before, and what `model.glb` writes is the same to the byte. The
largest opens in 8.8 ms for 14.8. A file of 3.2 MB that was not made for a bench: read 8.6 ms (serde_json 38.5, Node 13.8),
written 9.4 (9.0, 8.9).

## Slots

`std.pool` and `kit.ds.slotmap` are one thing twice, and a list threaded through the slots of a slab (11 of 15 have a linked
list) is what the user has wanted since 2026-12-20. Both are built, in two modules, since the second needs nothing of the first:

- **`std.pool`**: `Pool[T]` with `insert(x) -> Handle[T]`, the handle 8 bytes and saying what it is to; `get`, `get_ptr`,
  `remove`, `handle_of(ptr)`, `items()` by pointer, `clear`, and `reserve(n)`, after which `n` go in without asking for
  memory, so that room can be made before a lock is taken. Its pages never move, each twice the one before, so **a pointer
  to a value stays good until that value is removed**, which none of the others in the table below promises.
- **`std.chain`**: `Chain[T]`, a list through records that stay where they are, by a `Link` each has as a field:
  `Chain.new[Job](offsetof(Job, ready))`. `push_back`, `push_front`, `insert_after`, `insert_before`, `remove` from anywhere,
  `pop_front`, `pop_back`, `items`, `items_back`, a step each and no memory. A record is in as many chains at once as it has
  links, and may be in the pool and in no chain. Taking one out looks whether its neighbours point back, so a record moved,
  written over or in another chain stops the program where that is seen.

Records of 32 bytes, 100,000 of them, ns each, beside the `slotmap` 1.1.1 of Rust, which has both kinds:

| | insert | get, any order | walk, all held | remove | walk, half held | put one, take it |
|---|---:|---:|---:|---:|---:|---:|
| `std.pool` before | 28 | 19 | 1.2 | 20 | 7.5 | 9.6 |
| `kit.ds.slotmap` | 36 | 17 | 0.66 | 22 | 0.70 | 12.5 |
| **`std.pool`, built** | 16 | 6.4 | 0.83 | 6.2 | 9.5 | 5.6 |
| Rust, in place | 20 | 6.9 | 0.66 | 5.0 | 6.0 | 3.1 |
| Rust, side by side | 23 | 8.2 | 0.45 | 12 | 0.45 | 7.0 |

The rows in bold and of Rust were taken together, the first two on another day. With 1,000 of them, all in the cache, Rust's is
ahead: 3.8 against 8.6 to insert, 1.0 against 2.3 to get. Side by side walks a half-empty one ten times as fast, so `SlotMap`
stays in its kit.

The chain, its records in such a pool, beside C++'s `std::list`, 100,000 and any order where it says so:

| | put in | walk | to the front, any order | walk after that | first to the end | take out half | one in, one out |
|---|---:|---:|---:|---:|---:|---:|---:|
| `std.chain` | 24 | 2.5 | 12.3 | 11.3 | 11.5 | 10.2 | 22 |
| `std::list` | 45 | 10.7 | 13.7 | 11.3 | 13.2 | 19.6 | 51 |

Links by index, checked at each step, were tried first: 37 to the front and 38 from first to end. Pages that never move are
what lets a link be a pointer.

## A function and its data

A sort takes an order that sees nothing but the two items, so a sort of numbers by an outside table is written by hand; so is
taking out of a list what is older than now. Beside each function whose loop is long stands one that hands data on:

    sort.sort_with(ids, depth.slice(), fn(d: []f32, a: i64, b: i64) -> i64 { return cmp.compare(d[a], d[b]) })
    live.retain_with(now, fn(t: i64, x: Timer) -> bool { return x.at > t })

They are `sort_with`, `stable_with`, `select_nth_with` and `merge_with`, and `retain_with` of every collection that has
`retain`. Each is the one that is written out, and the plain one is a line that calls it (C14). `algo`'s `find_if`, `any`,
`all`, `count_if`, `min_index` and `max_index` get none: with data to hand on, a loop is as short. The searches take a
key of any type already.

## Regular expressions

12 of 15 languages have them. `kit.text.regex` has no groups and no `|`, and goes back over what it read: `a*a*a*a*b` against
160 `a`s takes 9.5 seconds (PERFORMANCE.md, 193). `std.regex` is written new and built in the copy; nothing used the kit's, and
it goes.

- **Time in proportion to the text, whatever the pattern**, as Go, RE2 and Rust promise. So there is no `\1` and no
  `(?=x)`: they are refused by name.
- **A pattern known when compiling is checked there**: `let DATE = regex.pattern(r"(\d{4})-(\d\d)")`, and a wrong one is a
  compile error that says at which byte. `regex.compile(text, alloc)` is for one from outside.
- `is_match`, `find`, `find_from`, `find_all`, `split`, `replace`; `groups`, `groups_from`, `all_groups`, by number or name.
- `\d`, `\w`, `\s`, `\b` and `(?i)` are ASCII: tables of Unicode's classes would be in every program that uses it. `.`,
  classes and ranges go by code point.

How: the pattern becomes a machine over bytes whose states are made when first come to, in 2 MB at most. Read forwards it says
where a match ends, backwards where it starts; the groups are worked out only for the match found. What a match may begin with
is looked for 32 bytes at a time, given up where the text is full of it.

| 2.9 MB of our own sources, ms | `std.regex` | Rust regex | Node 24 | Python 3.11 | C++ `std::regex` |
|---|---|---|---|---|---|
| `Allocator` | 0.13 | 0.10 | 1.09 | 2.18 | 0.34 |
| `(?i)allocator` | 0.88 | 0.56 | 1.07 | 20.1 | 10.1 |
| `\d{4}-\d\d-\d\d` | 1.14 | 2.08 | 2.79 | 47.8 | 17.7 |
| `[A-Za-z_]+\.[A-Za-z_]+\(` | 4.91 | 2.50 | 24.2 | 68.4 | 188 |
| `\b\w+ing\b` | 5.03 | 4.48 | 13.8 | 60.4 | 74.2 |
| `error\|panic\|assert` | 1.21 | 0.46 | 2.93 | 20.3 | 134 |
| `.*fixed.*` | 5.13 | 4.89 | 812 | 857 | 7,153 |
| `[a-z]+@[a-z]+` | 4.63 | 0.08 | 15.4 | 59.6 | 157 |
| `\s+\n` | 1.50 | 4.24 | 8.91 | 48.7 | 53.3 |
| `fn (\w+)\(([^)]*)\)`, with groups | 1.32 | 1.09 | 2.87 | 2.90 | 2.42 |

| a line of a log | `std.regex` | Rust regex | Rust regex-lite |
|---|---|---|---|
| six groups: made ready, µs | 8.4 | 185 | 7.1 |
| whether it fits / its groups, ns | 117 / 1,043 | 125 / 624 | 3,185 / 4,340 |
| `took \d+ ms`: made ready, µs | 2.0 | 17.3 | 1.7 |
| whether it fits / its groups, ns | 32 / 62 | 39 / 67 | 1,237 / 1,478 |
| `a*a*a*a*b` on 1,000,000 `a`s, ms | 1.6 | 1.4 | |
| added to a program, KB | 53 | 1,619 | |

Rust's was given ASCII classes, to do the same work. Where it stays ahead it looks for something in the middle of a match
(the `@`), or for several words at once.

190,000 random patterns, each with a text, give Rust's matches and Rust's groups, every one; 50,000 of them again with a table
of 3 KB, with looking ahead given up almost at once, with groups by the slower way, and in a `--debug` build. (Left out:
`(x){0}`, a group that Rust forgets and that is there here, holding nothing.) 120,000 patterns of random marks are taken or
refused, and none stops the program. `a**` is refused.

## Under the surface

**What a module brings with it.** A module asks only for what it uses, and what its tests alone need comes by `test use`. `std.map` brings
11 modules where it brought 21, `std.sort` 6 for 17, `std.deque` 5 for 17, `std.rand` 6 for 17: two took `min` and `max` from
`std.math`, and the start of a hash asks Windows itself (`win32.ProcessPrng`) and not `std.rand`.

- 290 public functions have no comment. Each gets one: what it promises, and what it costs where that surprises.
- 28 functions of Windows are declared in two to six modules. They are declared once, in `std.win32`.
- Comments and SPEC.md say a `Writer` has `write_str`; it has `write_some` (BUGS 787).
- `rails/std` holds stand-ins for six of these modules, which change with them (Names, **Rails**).

## The order it is built in

The compiler, then names, so that nothing is named twice, then what is moved and added. The milestones are in ROADMAP.md, with what
each one takes from here:

| Wave | milestones | what |
|---|---|---|
| 87 | M460 to M468 | the compiler, C1 to C27 |
| 88 | M469, M470 | names, and rails' own copies |
| 89 | M471 to M473 | speed: the bench beside Rust, sorts and text, threads and clocks |
| 90 | M474 to M477 | from the kits, and new |
| 91 | M478 to M481 | records and JSON, slots, regular expressions, under the surface; then this file goes |

What the trial taught about single steps:

- The channel is a ring whose slots say whose turn it is, its lock only for sleeping: no slower with several senders. With it
  `kit/tests/jobs_delivery.str` changes: it gives `pump` 1 ns and wants it to stop after one entry, but the clock moves 100 ns at a
  time and an entry can now be served within one step (2 of 150 runs failed). Its `deliver_count` waits for the clock to move, and
  600 runs pass.
- The trial switches (`knob`, `X_..`, `STRATA_KNOBS`) and the marks that time a phase are not part of it.
- C4, C5 and C10 are the three that can make a wrong program out of a right one. Each goes in by itself, with its random programs.
