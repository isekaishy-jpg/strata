# Pattern Matching in Strata

A design, worked out with the user between 2026-12-18 and 21, for what a pattern is, what a name
in one means, and what the compiler makes of a `match`. It is the work the design of text began as and set
aside until text was settled, and it stands on that design (SPEC.md: what a `str` is and what `==` means) and
on the design of choices and fixed values (SPEC.md, "Choices, and types described" and
"Constants"; the table a `match` on text gets is under "Measured for text", below). Nothing
decided in those is gone over again here.

Strata is an alpha with no users beyond its authors, so this design breaks what it needs to.
Part of it is built already and part is not; "What came before" says which. The measurements
were taken on the compiler as it stands.

What the user decided is under "Decisions", and no question is left open. What was settled by
survey and by the rule is set apart after them, so that it can be overruled without touching the
decisions.

## What it is for

The aims are the user's: one way to do a thing; run time and the time to build;
power at Strata's density; easy to guess; the same when compiling as when running. One more was
the test every form here was put to, in the user's words: **"an ai that gets this wrong in code
can be problematic, or it doesnt use it is more likely if its bad."**

A reader or a model arriving from another language guesses at a form, and the guess goes one of
three ways:

- it is right;
- it does not compile, and the message says what to write;
- it compiles and means something else.

Only the third does harm. So each form here is the one most would guess, and where a guess is
wrong the design makes it fail to compile. Nothing is allowed to mean, in silence, something
other than what it looks like.

How a choice of how is made is the user's rule of 2026-12-21: **the size of the program counts for
less than its speed when it runs and the speed of the build; and a name or a form is the one a
reader, or a model, arriving from another language would guess.** Such choices are surveyed
and measured, not asked.

## What came before

**What a `match` takes today** (tried on the compiler, 2026-12-21):

| Works | Refused |
|---|---|
| a variant, with names for what it carries | a text literal |
| a variant inside a variant, bare or with its type (M292) | a named constant, alone or inside a variant |
| a number, a character, `true` and `false`, at any depth | a tuple, a record, an array, a slice |
| a range written `a..=b` (M82) | `ok` and `err` |
| `null`, then a name for the value | a pattern for the value inside an optional |
| alternatives with `\|` that bind nothing | alternatives that bind a name |
| a guard | a `match` on a pointer (`s.*` must be written) |
| `let` and `var` taking a tuple apart | `let` taking a record apart; a loop taking a tuple apart |

Every value must be covered, or the build fails. An arm no value can reach is an error already:
a value repeated, a range wholly inside the arms above it, an arm after `_`.

**The trap that is live today.** A name in a pattern that is not a variant binds, whatever it
looks like. With `type Btn = | Left | Right`, the arm `Down(Lefft, x, y)` compiles and matches
every button, `Lefft` being taken for a new name. A named constant falls the same way:
`Key(SPACE)` binds a new `SPACE` and matches every key.

**What the code does for want of the rest** (688 `match` sites across this repository and
Strata3D2):

| | Count |
|---|---|
| Arms that bind a name and at once test it with `if` | 87 |
| Chains of `==` against text literals | 71, the longest 119 long |
| Text turned to a variant, or back, by hand | 166 |
| Tests of the start of a text against a literal | 78 |
| Tests of the end of a text against a literal | 28 |
| Tests of a first byte, `s[0] == '-'` | 65 |
| `let` or `var` taking a tuple apart | 411 |
| Runs of `let`s each taking one field of the same record | 177 (31 keep the fields' own names) |
| Arms with a guard | 0 |
| Arms that put a new value where the matched one was | 2 |

Of the 87, those that test against a variant, a number or a flag could be written as nested
patterns today and are not; those that test against a named constant cannot be until a constant
is a pattern.

**How names are written.** 1,628 variants are declared, every one capitalised. 929 names are
bound in arms, none capitalised. Of 746 arm bindings checked against the constants of their own
file, none shares a name with one. 179 module-level constants are written in lower case, 136 of
them in Strata3D2.

## The design

### A pattern is spelled like the value

A pattern is written as the value it matches would be written, with names where parts are to be
taken out and `_` where a part is not wanted. There is no second notation to learn: whoever can
write the value can write its pattern.

| The value | Its pattern | Notes |
|---|---|---|
| a number, a character, `true`, `false`, a text | the literal | no pattern for a float: equality on one is seldom meant |
| a constant | its name | by the rule for names, below |
| a number or character in a span | `a..=b` | both ends included, as today |
| a variant | `Sq(n)`, `Dot`, `Shape.Dot` | bare where the place gives the type |
| an optional | `null`, or the pattern for the value | |
| a result | `ok(v)`, `err(e)` | |
| a tuple | `(a, b)` | |
| a record | `P { x: a, y: 0 }`, `P { x, y }`, `P { x, .. }` | `..` for the fields not named |
| an array | `[a, b, c]` | its length is known |
| a slice or a row | `[first, ..rest]`, `[.., last]`, `[a, ^rest]` | one rest: `..` ignores it, `..name` binds it as a slice, `^name` as a row |
| a text | `"GET " ..path`, `"#" ..`, `"POST " ^body` | see "Text" |

Patterns go inside patterns to any depth.

### What a name means

| A name in a pattern | Means |
|---|---|
| Capitalised | a test against the variant or the constant of that name. An error if it names neither |
| Lower case, bare | a new name, bound to that part. An error if a constant can be seen by that name, or the type matched has a variant of that name |
| In backticks | a test against the value that name has already. An error if nothing has that name |

```strata
match ev {
    MouseDown(Left, x, y) => ...      // Left is tested; x and y are bound
    KeyDown(SPACE) => ...             // a constant, tested
    KeyDown(`quit_key`) => ...        // a lower-case constant or a local, tested
    KeyDown(k) => ...                 // any key, bound to k
    _ => ...
}
```

The rule is for a name standing alone where a value would stand. A name with its type or its
module before it, `Btn.Left` or `keys.space`, is that thing and is a test. The type that heads a
record's pattern is no such name.

- **A capitalised name never binds.** So a variant misspelt is an error where today it is a new
  name that matches everything.
- **A collision is a failure.** A bare lower-case name that is also a constant in sight, or a
  variant of the type matched, does not bind over it and does not test against it: the build
  stops and the message says to write it in backticks to compare, or to choose another name to
  bind.
- **A capitalised name that is both** a variant of the type matched and a constant in sight is
  an error of the same kind, cured by writing the type or the module before it.
- **A backticked constant is a constant pattern in full:** its value is known, so it takes part
  in the tests the compiler lays out and in the check that every value is covered.
- **A backticked local is a comparison when the program runs,** as a guard would be, and covers
  nothing for that check.
- **A name bound and never read is warned of,** as a variable is.
- **A local or a parameter of the same name is shadowed,** as everywhere in Strata. That is the
  ordinary rule and is left alone.

### What a bound name holds

- **A bound name is a copy that cannot be assigned to,** as a parameter is and as a loop's item
  is. Replacing the thing matched inside the arm leaves the name as it was.
- **`&name` binds a view:** a pointer to that part where it lies, for changing it in place, or
  for reading something large with no copy promised.
- **A `match` on a pointer matches what it points at,** as a dot on a pointer reaches a field of
  what it points at. A bare name for the whole still binds the pointer given.

```strata
fn grow(s: *Shape) {
    match s {
        Sq(&n) => { n.* += 5 }        // changes the square where it is
        Box(w, h) => ...              // w and h are copies
        Dot => {}
    }
}
```

What may be done through `&name` is what REFERENCE.md ("Bindings") says of every view: it is the
programmer's to mind, and it must not outlive what it points into. `&name` needs the thing
matched to have a place: a variable, a field, an item, what a pointer points at. On the result
of a call it is refused.

**The copy is in the meaning, not in the program.** Where nothing can change the thing matched
while the name is in use, the compiler makes no copy, and reads the part where it lies. This is
required of it, as all such work is: the user decided that the compiler doing it is required, not
hoped for. It is not so today (PERFORMANCE.md, 65).

### Text

A text literal is a pattern, and matches a text equal to it by `==`: the same bytes.

**A rest mark beside a text literal** means "and then anything", and is the same three marks a
slice has:

```strata
match line {
    "GET " ..path  => ...     // path is what follows, as a text
    "POST " ^body  => ...     // body is a row from there on
    "#" ..         => ...     // begins with #, the rest not wanted
    ..stem ".str"  => ...     // ends with .str; stem is what came before
    "" => ...
    _ => ...
}
```

- `..name` is a piece of the text, so it is a `str` with its length.
- `^name` is a row from there on, the cursor for going on through a buffer. It follows the
  literal only, a row having no end to count back from.
- One rest to a pattern, as in a slice.
- A text is a run of bytes, so a slice pattern applies to it as well: `['-', ..digits]`.

### Guards and alternatives

- **A guard is any condition after the pattern:** `Box(w, h) if w > h => ...`. When it fails,
  matching goes on to the next arm, which nothing written inside the arm can do. An arm with a
  guard covers nothing for the check that every value is covered.
- **One guard to an arm,** standing after all its alternatives.
- **Alternatives may bind,** if each binds the same names at the same types:
  `Sq(n) | Circle(n) => ...`.

The three do not overlap. A pattern says the shape and the fixed values; a backtick says "equal
to this named value"; a guard says every other condition. Of the 87 arms that test a name they
have just bound, about a fifth test an ordering or call a function, and those are the guard's.

### `let` and `var`

`let` and `var` take any pattern that cannot fail: a name, a tuple, a record, an array, any of
these inside another, a choice of one variant.

```strata
let (q, r) = divmod(a, b)             // as today
let Rect { w, h, .. } = frame         // new
var [r, g, b, a] = pixel              // new; the four names may be assigned to
```

"Cannot fail" is not a list of forms. It is the question a `match` is already asked, put to one
pattern: does it cover every value? A pattern that can fail belongs in a `match`.

### Every value covered, and no arm wasted

- **Every value is covered or the build fails,** as today, for every form above.
- **An arm no value can reach is an error,** as today, for every form above.
- **Arms that share some values are allowed,** the first to match being taken:
  `0..=9` then `5..=20`.

### What the compiler makes of it

The work is in two places, and stays so.

**The front lays a `match` out as a tree of plain tests** (decision 8): a part once tested is not
tested again in a later arm, an outer tag is read once, and an arm reached by more than one way
through the tree is one block jumped to, not a copy for each way.

**The optimizer's last pass turns a run of tests of one value into a dispatch**
(`form_switches` in `src/opt.rs`), and has done since before this design. It reads the run as a
map from values to arms whatever order the tests came in, so spans, alternatives and an
`if`/`else if` chain written by hand all come to the same thing:

| The values | Becomes | Measured |
|---|---|---|
| close together, the arms being code | a table of jumps | 6.7 ns, Rust 6.9 |
| close together, the arms being constants | a table of the values, no jump | 2.1 ns, Rust 1.8 |
| far apart | a search by halves | 4.7 ns, Rust 4.8 to 6.9 |
| fewer than four tests | the tests as written | an arm and `_` is the `==` it could have been |

A second `match` on a value just matched is joined to the first, and an arm with a guard costs
what the test alone costs (2.1 ns, Rust 2.3).

**What it must do and does not yet:**

- **Read a part where it lies** (PERFORMANCE.md, 65). A `match` through a pointer copies the
  whole value into the frame and then each part bound into a place of its own.
- **Test a tag by reading the tag** (68). An `==` against a variant reads every part of the
  value first.
- **Not test an outer tag again inside** (66). Today a table chooses by the tag and each arm
  then tests it afresh.
- **Make one block of arms that are alike** (67), before the dispatch is formed, so that the
  table has fewer ends.
- **Answer yes or no over several variants by one test of a bit** (68), as LLVM does where the
  values span no more than a word.
- **Write a function that is one `match` in at its calls** (69). The inliner counts its arms
  before the last pass has made them a table of three blocks.
- **Whole texts as arms are a table,** the perfect hash `parse` is found by: about 6 ns a
  lookup where a tree of comparisons took 19.
- **A text with a rest is a comparison of the literal's bytes,** a word at a time, after one
  test that the text is long enough. Arms that begin alike share the test of what they share.

### Hints

`strata lint` gives a hint where what was written has a plainer spelling, and each hint carries
its fix, as the three it has today do. Four are added, each for a thing the code does often:

| Hint | For | Becomes | Found |
|---|---|---|---|
| `test_in_pattern` | an arm that binds a name and at once tests it, in its body or its guard, against a variant, a literal or a constant | the test written in the pattern | 87 arms, about 68 fitting |
| `chain_is_match` | three or more `if`/`else if` testing one thing with `==` | a `match` | 149 chains of 723 tests, the longest 49; 71 more on text |
| `match_is_eq` | a `match` of one arm that carries nothing, and `_` | `if x == V` | 154 |
| `same_arms` | arms with the same body, written apart | one arm, joined with `\|` | 17 arms in 12 places |

None is for speed: each pair comes to the same code, or will. They are for the reader, and for
a model that reads Strata's own code to learn its habits.

**Not hints:**

- **A `match` on a choice that ends in `_`.** 476 of the 621 do. A hint on three in four is
  noise, and a `match` that names every variant already fails to build when one is added.
- **A `match` of one arm that carries values, and `_`.** 168 of them. It is the form the
  language has for this, `if let` having been turned down.
- **A `match` on a `bool`.** None was found to hint at.

### What a guess from elsewhere is told

A form brought from another language does not compile, and what the compiler then says is the
teaching. Each of these is refused today, most with a message about the parser's state:

| Written | From | Told to write |
|---|---|---|
| `Some(v)`, `None` | Rust, Swift | `null`, and a name or a pattern for the value (said today) |
| `Ok(v)`, `Err(e)` | Rust | `ok(v)`, `err(e)` |
| `if let`, `while let` | Rust, Swift | a `match`, or `==` for a variant that carries nothing |
| `1..5`, `1...5` | Rust, Swift, Zig | `1..=5` |
| `default`, `else`, `case` | C, Go, Zig, Swift | `_`, and no word before an arm |
| `->` | Java, C#, Kotlin | `=>` |
| `1, 2 =>` | Go, Swift, Zig | `1 \| 2 =>` |
| `n @ 1..=5` | Rust | a name and a guard |
| `ref n`, `&mut n`, `\|*n\|` | Rust, Zig | `&n` |
| `n = ...` on a bound name | any | `&n`, and write through it |
| a capitalised name that is nothing | a misspelling | the variants it could have been |
| a lower-case name that is a constant | Rust, where it would test | backticks to compare, another name to bind |

### What it is not

Turned down, and not to be added by degrees:

- **`is`, `if let`, `while let`.** A test for one variant is `==` (M292); the rest is a `match`.
- **A pattern that runs code:** extractors, views, active patterns.
- **A pattern for a float.**
- **A binding that is a copy or a view by what is matched,** with nothing in the pattern to show
  which, as Rust has it. A view is marked.
- **A mark in place of the errors.** The backtick lets a name be said to be a value. It does not
  catch the name that was meant to be one and was left bare; the errors do.

## What must change

Compiler work, with nothing in it left to decide:

- The rule for names: the two errors, the backtick, and the messages that say what to write.
- A named constant as a pattern.
- Patterns for a tuple, a record, an array, a slice and a row; `ok` and `err`; a pattern for the
  value in an optional.
- Text as a pattern, whole and with a rest, and its table.
- `&name`, and a `match` on a pointer.
- Alternatives that bind.
- `let` and `var` taking any pattern that cannot fail.
- The field written by its name alone, in a record's pattern and in its literal.
- One tree of tests in place of today's lowering, and the check for cover and for wasted arms
  carried to the new forms.
- PERFORMANCE.md's items 65 to 69.
- The four hints, each with its fix, and the messages for a guess from elsewhere.
- The warning for a name bound and never read.
- The formatter, the editor's support and `strata lint` taught the new forms; REFERENCE.md and
  SPEC.md brought into line.
- Benches for each lowering, taken as it is built.
- `std` and the kits brought into line: the 87 arms, the 71 chains, the tests of a text's start.

## Decisions

**The core, settled first** (2026-12-18), and taken as fixed by everything after:

1. **A pattern is spelled like the value's literal.**
2. **A name that is a variant or a constant is a test; any other name binds,** and one bound and
   never read is warned of.
3. **The forms:** literals, constants, ranges, choices, optionals, `ok` and `err`, tuples,
   records with `..`, arrays, slices and rows with a rest written `..`, `..name` or `^name`.
4. **Alternatives may bind the same names.**
5. **One guard to an arm.**
6. **No `is`, no `if let`, no extractors, no float constants.**
7. **Text is a pattern,** which reopens and reverses the ruling of 2026-12-15, text having been
   settled since.
8. **A `match` is lowered as a tree of tests, and a `match` on text as a table.**

**The user's, on 2026-12-21:**

9. **A capitalised name in a pattern must be a variant or a constant,** or it is an error.
10. **A collision is a failure.** A lower-case name that is also a constant in sight is an
    error, not a binding and not a test.
11. **A backtick marks a name as a value to compare against,** and both errors are kept with
    it. Chosen over the errors alone, which left a lower-case constant of the same file with no
    way to be written as a pattern, and over the mark alone, which catches nothing.
12. **Guards stay.** The backtick does not take their place: it says equality with a named
    value and no more.
13. **A bound name is a copy,** as a parameter and a loop's item are.
14. **`&name` binds a view,** for changing a value in place, and a `match` on a pointer matches
    what it points at. Rust's way, a view by what is matched and unmarked, was turned down.
15. **A text literal followed by a rest mark matches the start of a text and binds what
    follows,** with the marks a slice has: `..name` and `^name`. Nothing new was added for it.
16. **`let` takes any pattern that cannot fail,** records among them.

## Still to decide

Nothing.

## Left for later

Not open questions: none is needed for the design to stand, and none is closed off by it.

- **A loop's item as a pattern,** `loop (k, v) in pairs`, which is refused today. It would
  follow decision 16's reasoning and was not gone over.
- **A parameter as a pattern.**
- **A span open at one end,** `..=9` or `100..`. It would be read beside the rest marks of a
  slice, and a guard says it meanwhile.

## Settled by survey and by the rule

Choices of how, not of what, each settled by what was tried or counted and by the rule under
"What it is for".
None was asked of the user, and any may be overruled without touching the decisions.

- **A variant written in lower case falls under decision 10 as a constant does.** Strata lets a
  variant be written so, and matched bare it is a test today. Left so, it would be the one
  lower-case name that tests, and one misspelt would bind in silence, the trap decision 9
  closes. So bare it is a collision, and it is written in backticks or with its type. None of
  the 1,628 variants declared is in lower case, so nothing breaks.
- **A span in a pattern stays `a..=b`, both ends included.** It is what is built, what Rust
  writes in a pattern, and the form in which both ends are meant: `'a'..='z'`. An end left out
  cannot name the largest value of a type. `a..b` in a pattern stays refused, and its message
  says to write `..=`. The code writes a span in a pattern 4 times.
- **An arm no value can reach is an error, and arms that share values are not.** It is what the
  compiler does today, what C# and Zig do for an arm wholly covered, and the stricter of the
  ways surveyed; Rust, Swift and OCaml only warn. A `match` in Strata is read in order, so the
  first arm to match is what a reader expects.
- **A field written by its name alone,** `P { x, y }`, is the field bound to a name the same,
  **and a record's literal takes the same form,** which it refuses today. A pattern is the
  literal's spelling, so the one cannot have a form the other lacks. Rust and JavaScript write
  both so, and it is what a model writes first. Of 46,319 fields given in record literals,
  2,095 give the field's own name again.
- **The rest of a text may stand before the literal as well as after,** `..stem ".str"`, as a
  slice's rest may stand at either end. The user's decision 15 was for the start of a text; the
  end follows by the slice's rule and by 28 tests of a text's end in the code. `^name` follows
  only.
- **The view is written `&name`,** the mark that takes an address everywhere else in Strata, as
  Odin writes it. Zig writes `*name`, which in Strata is a type. In Rust `&n` in a pattern means
  the opposite, a look through a reference; a reader who takes it so has a pointer where a
  value was expected, and that does not compile.
- **`&name` on the result of a call is refused.** It is the choice that can be loosened later
  without breaking anything.
- **The backtick,** which nothing in Strata's syntax uses today. Scala marks a name so with the
  same sign. Elixir's sign is `^`, which is Strata's for a row.
- **"Cannot fail" is the check for cover put to one pattern,** not a list of forms, so a choice
  of one variant may be taken apart by `let` with no rule added for it.

**Of the compiler's work:**

- **A tree of tests, not tests in the order written.** A tree never tests a part twice; tests
  in order keep the code small and may test again. The rule puts size last, so it is the tree,
  with arms shared so that only tests are repeated and no arm's code is. Should one `match` grow
  out of hand, that `match` falls back to its arms in order: the build's speed is in the rule
  too. Which part to test first follows Maranget's heuristics, and is measured when built.
- **Tables are formed last, from plain tests,** as now and as LLVM does it: the parts fit for a
  table or a test of bits are found first, and a search by halves is built round them. So no
  pass before the last need know of a table, and code written as a chain of `if` gets one too.
- **A table from four tests up,** as now. Go waits for eight, which its authors call arbitrary;
  the reckoning that a search by halves mispredicts more than a table from about four on is the
  one Strata's figure agrees with.
- **Arms alike are made one by the optimizer, not only told of by a hint.** Written apart they
  take 5.5 ns where joined they take 3.7; LLVM merges them.
- **A hint has a fix or is not a hint,** as the three today. So nothing is hinted at that the
  tool cannot rewrite.

## What was checked

Tried on the compiler on 2026-12-21, unless said otherwise. The probes are small programs, not
kept in the repository.

**Names**

- `Down(Left, x, y)` and `Focus(false)` work; `Down(Btn.Left, x, y)` works.
- `Down(Lefft, x, y)`, `Lefft` being no variant, compiles and matches every button.
- `Key(SPACE)` with `let SPACE: i64 = 32` at module level is refused as a duplicate arm, the
  name having been bound; `SPACE => ...` on an `i64` is refused as a variant pattern.
- A name may be declared again in the same block, in an inner block, over a parameter, over a
  module-level constant, and by a pattern over any of these. Arm bindings that reuse an earlier
  local's name: 24; a parameter's: 4.
- The backtick appears in the compiler's source only in the reader of doc comments and in the
  linker, not in the lexer.
- `type Dir = | up_ | down` is accepted, and `down => ...` in a `match` on it is a test.

**Bindings**

- The thing matched replaced inside the arm, then the bound name read: the old value, for a
  choice and for an optional. Assigning to a bound name is refused, as it is to a loop's item.
- `match s.*` on a `*Shape` works; `match s` does not.
- One number read out of a variant through a `match`, by the bytes the variant carries: 16
  bytes 5.3 ns; 64 bytes 5.9; 256 bytes 10.0; 1,024 bytes 41.8 to 47.2. Read directly: 2.3
  (20,000,000 calls; PERFORMANCE.md, 65).
- What a `match` is on: a variable, a field or an item 612 times; another expression 55; what a
  pointer points at 12; the result of a call 9.

**Arms**

- `1 | 2 | 3` then `3`: refused, "duplicate match arm for value 3". `0..=9`, `5..=20`, then
  `6..=8`: the third refused. An arm after `_`: refused. `0..=9` then `5..=20` alone: accepted.
- A `match` on a `bool` that leaves `false` out: refused.
- A choice of one variant matched by one arm: accepted.

**`let`, `var`, loops, literals**

- `let (a, b) = ...` and `var (a, b) = ...` work. `let P { x, y } = p` is refused. `loop (a, b)
  in ps[0..2]` is refused.
- `P { x, y }` as a literal is refused: "expected ':'".
- The field written by its name alone makes nothing harder to read for the parser. Whether a
  brace after a name opens a record's literal is settled by where the expression stands
  (`allow_struct_lit` in `src/parser.rs`), not by what follows the brace: `if n == DONE { y }`
  is a block today.
- An arm may begin with `..`, as `..stem ".str"` does. `..` is read only in a loop's head, in
  a pattern and between the brackets of a slice, so it cannot carry on the arm before, though
  arms need no comma between them.

**Of the 87 arms that bind a name and at once test it:** 23 test equality with one name; 7 test
against a literal; 38 test otherwise, a flag for the most part; 8 test an ordering; 11 call a
function. The counts are by pattern over the text of the code and are near, not exact.

**What a `match` becomes** (`strata ir`, twelve small functions): eight arms of code on a
number, eight variants carrying values, and nested patterns each get a table of jumps; sixteen
arms of constants and a `match` of character classes get a table of values, of 16 and of 114
bytes; eight values far apart get a search by halves; two `match`es on one value in a row are
one dispatch; `if k == 0 {} else if k == 1 {} ...` six long gets the table a `match` gets.
`match s.* { Dot => ..., _ => ... }` and `s.* == Shape.Dot` are the same code, and both load
every part of the value and read only the tag.

**Timed against Rust** (rustc 1.95, `-C opt-level=3`), 20,480,000 calls over 4,096 inputs in no
order, ns a call. Strata keeps each of these as a call but the guarded one, so Rust with its
calls kept is the like comparison:

| | Strata | Rust, calls kept | Rust, free to inline |
|---|---|---|---|
| 8 arms of code on a number | 6.6 to 7.0 | 6.9 | 6.4 |
| 16 arms of constants | 2.1 to 2.2 | 1.8 | 1.8 |
| 8 values far apart | 4.6 to 5.0 | 6.9 | 4.8 |
| character classes | 1.5 to 1.6 | 1.8 | 0.8 |
| the same, a 256-byte table by hand | 0.44 | | |
| 8 variants carrying values | 9.7 to 10.4 | 6.9 | 7.4 |
| nested patterns | 10.0 to 11.3 | 6.5 | 6.7 |
| the same, a `match` in a `match` | 9.5 to 10.0 | | |
| yes or no over 8 variants | 2.2 | 0.9 | 1.1 |
| arms with guards | 2.1 | 2.3 | 3.5 |
| arms alike, written apart | 5.5 to 5.6 | 4.1 | 3.6 |
| the same, joined with `\|` | 3.7 to 3.8 | | |

**What the code would be hinted at** (652 `match` sites read, 2,349 arms; counted by pattern
over the text, so near and not exact): 322 are one arm and `_`, of which 154 have an arm that
carries nothing; 476 on a choice end in `_`, and in 129 of those it does nothing; 145 name
every variant; 12 have arms alike written apart, 17 arms in all; 149 chains of three or more
`if`/`else if` test one thing with `==`, 723 tests, the longest 49.

**What the compiler says today** to a form from elsewhere: `Some(v)` on an optional, "a match
on ?i64 takes `null` and a name for its value"; `if let`, "expected expression, found `let`";
`k @ 1..=5`, "unexpected character '@'"; `1..5` and `1...5`, "expected '=>'"; `else`, "expected
match pattern"; `case 1`, `1 -> 1` and `1, 2 =>`, "expected '=>'"; `default => 0` and `x if x >
2 => 1` on a number, "variant pattern requires tagged union scrutinee", a bare name on a number
not binding today.

**The inliner's limits** (`src/inline.rs`): 24 for a function written in at a call, 12 blocks at
most. It runs at the head of `optimize_program` and `form_switches` at its end.

**Other languages** were gone over for each question: Rust, Swift, Zig, Odin, C3, Go, C#, Scala,
Elixir, OCaml, Python and JavaScript. For the questions of 2026-12-21 they were set down from
what is known of them and not read afresh, so each claim about one is to be looked up before it
is leaned on. What is said of LLVM, Go, Clippy and Maranget under "Of the compiler's work" was
read on 2026-12-21, from the sources below.

## Measured for text: choosing by a name

Taken on 2026-12-20 for the design of text, and carried here as the documents that held it
went: best of five to seven runs on one machine that was doing other work, nanoseconds a lookup, over 106 keys from
`kit/synth/instrument.str` (1 to 13 bytes) with one in nine a miss, each way written out by hand.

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

A rotate in the hash is `bits.rotl`, one instruction, where shifts are four.

## Sources

- LLVM's lowering of a switch, the parts for tables and bit tests found first:
  <https://llvm.org/docs/doxygen/SwitchLoweringUtils_8cpp_source.html>,
  <https://reviews.llvm.org/D8649?id=22850>
- LLVM making one of arms alike: <https://llvm.org/doxygen/SimplifyCFGPass_8cpp_source.html>,
  <https://llvm.googlesource.com/llvm-project/+/fddc2c05b8153c15d565135ba9b394a14f2d5e87>
- Go's tables, eight cases and one entry in four filled, and a search by halves otherwise:
  <https://go.googlesource.com/go/+/HEAD/src/cmd/compile/internal/walk/switch.go>,
  <https://golang.org/issue/56253>, <https://golang.org/issue/5496>
- Maranget, "Compiling Pattern Matching to Good Decision Trees":
  <https://www.cs.tufts.edu/~nr/cs257/archive/luc-maranget/good-trees08.pdf>
- Clippy's lints on `match` (`single_match`, `match_same_arms`, `collapsible_match`,
  `wildcard_enum_match_arm`, which is off unless asked for):
  <https://doc.rust-lang.org/clippy/lints.html>,
  <https://rust.googlesource.com/rust-clippy/+/refs/heads/master/clippy_lints/src/matches/>
