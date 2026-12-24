# Missing values and failures in Strata

The design for `?T`, "there may be nothing here", and `T ! E`, "this may fail, and here is why".

**Status, 2026-12-24.** Nothing here is in Strata yet. Every language rule below was tried, all of them together, in a scratch copy of the 1.10.2 compiler. The changes to `std` were not tried.

## 1. The system on one page

> A step gives you what you asked for, or says that there is nothing, or tells you why it could not. You always know which, and a failure is never lost by accident.

**A function's first line says what can come out of it.**

| What can come out | Written | Example |
|---|---|---|
| A value, always | `T` | the length of a text |
| Yes or no, both good answers | `bool` | does this text start with a digit? |
| A value, or nothing, and nobody would ask why | `?T` | look a name up in a table |
| Done, or why not | `void ! E` | delete this file |
| A value, or why not | `T ! E` | read this file |
| A value, or nothing, or why not | `?T ! E` | a setting: it may be left out, and it may be written wrongly |

To choose: **would anyone ask "why not?"** If they would, it is a failure. A `false` that means "it did not work" is a failure in disguise, and belongs in the fourth line.

A mistake in the program itself is none of these. `assert`, `panic` and `unreachable` stop the program, as today.

**There are five things to do about it, and each has one way.**

| You want to | Write |
|---|---|
| Hand the failure to your caller | `try` |
| Use something else, or do something about the failure here | `catch` |
| Do something different for each outcome | `match` |
| Find out whether there is a value | `x == null`, `x != null` |
| Ignore the outcome on purpose | `_ = call()` |

Trying again is a `loop` around one of these. `defer` tidies up however the function ends, and `errdefer` undoes work when it fails.

All of that is in Strata today. What follows makes the pieces fit each other.

## 2. One setting, three programs

A level file has a size in it. The size can be there, be left out, or be nonsense. One function reads it, `get_size() -> ?i64 ! FileErr`, and three programs want different things from it.

**The editor** uses 64 when the size is left out, and reports nonsense:

```strata
fn editor_size() -> i64 ! FileErr {
    let size = match try get_size() {
        null => 64
        n => n
    }
    return ok(size)
}
```

**The checker** wants both problems reported, in its own words:

```strata
fn checked_size() -> i64 ! LevelErr {
    let size = match get_size() {
        ok(null) => return err(LevelErr.NoSize)
        ok(n) => n
        err(e) => return err(LevelErr.BadFile(e))
    }
    return ok(size)
}
```

**The copier** hands on whatever it was told, all three outcomes: `return get_size()`.

The first and the last work today. The second does not, for two reasons, and it is the plainest way to say what is meant. Rules 1 and 2 are what it needs.

## 3. The rules that change

### Rule 1. A branch gives a value, or it leaves

Where an `if`, a `match` or a `catch` is used for its value, each branch either gives one or leaves with `return`, `break`, `continue`, `panic` or `unreachable`.

```strata
let size = match read_size() {
    ok(n) => n
    err(Busy) if tries < 3 => continue
    err(e) => return err(e)
}
```

**Today** only a `catch` with braces may do this. A `match` or an `if` may not, so trying again and choosing a value do not fit in one `match`. A `catch` whose braces end in an `if` or a `match` is refused too, though the same thing without braces is accepted.

- Leaving is a branch, never a part of a larger expression: `f(return 1)` stays refused. So the place where a function may leave is always the start of a branch or the end of its block.
- After `catch`, as after `=>`, a branch that only leaves needs no braces: `catch |e| return err(LevelErr.BadFile(e))`, `catch panic("no window")`.
- If every branch leaves there is no value, and that is an error: write it as a statement.
- `defer` and `errdefer` run as they do for any `return`, `break` or `continue`.

*Elsewhere:* Rust, Kotlin and Zig allow this. [Swift](https://github.com/swiftlang/swift-evolution/blob/main/proposals/0380-if-switch-expressions.md) left it out, since a function might then leave from the middle of an expression, and [Java](https://openjdk.org/jeps/361) allows only an exception there. Swift's worry is a fair one. The first point above answers it.

### Rule 2. Three outcomes, three arms

After an arm `ok(null)`, the name in `ok(n)` is the value itself.

```strata
match get_size() {
    ok(null) => fmt.println("left out")
    ok(n) => fmt.println("{}", n + 1)
    err(e) => fmt.println("{}", e)
}
```

**Today** `n` is still a `?i64` there, though nothing can be missing any more, so a second `match` has to go inside the first.

- It is what a check already does: after `if x == null { return }`, `x` is a value.
- `ok(null)` comes first. The other way round, `ok(n)` has already taken every success, and the compiler refuses the `ok(null)` after it, as it does today. Nothing changes its meaning quietly.
- An `ok(null)` with a condition, `ok(null) if b`, does not count, since null may still get past it.
- Without an `ok(null)` arm, `ok(n)` is the whole `?T`, as today. This matters to a function written for any `T`, which must hand on a `?i64` untouched.

*Elsewhere:* Rust matches the same three outcomes in one `match`.

### Rule 3. `catch null` works for every type

`return read_size() catch null` turns a failure into "nothing there", in a function that gives a `?i64`.

**Today** it works if the value is a pointer and is refused if it is a number, a text or a record. The reason is how the compiler stores them, which is no reason to the person writing it. A `match` with an arm `err(_) => null` already works for all of them.

If the call already gives a `?T`, `catch null` keeps today's meaning.

### Rule 4. A loop over something that can fail

`loop x in list` asks `list` for the next item until there is none. If asking can fail, the loop says `try`:

```strata
fn total(level: *Level) -> i64 ! FileErr {
    var sum = 0
    loop try size in level {
        sum += size
    }
    return ok(sum)
}
```

It means `let size = try level.next()` at the top of each turn. A failure leaves the function as any `try` does, with its `defer`s and `errdefer`s.

**Today** a loop only accepts something that cannot fail. So whoever writes the thing being looped over has to hide its failures, and `std` does so twice (section 6). This is the one new form in the design.

- `loop x in it` over something that can fail is an error: ``next of `Level` can fail with FileErr, and this loop has no `try` ``.
- `loop try x in it` over something that cannot fail is an error too, so `try` always means something.
- To do something else about a failure, such as skip an item, write the loop out: `loop { let x = it.next() catch { ... } ... }`.

*Elsewhere:* Swift marks such a loop in the same place, [`for try await line in ...`](https://github.com/swiftlang/swift-evolution/blob/main/proposals/0298-asyncsequence.md). [Rust](https://doc.rust-lang.org/std/fs/struct.ReadDir.html) hands the loop a result for each item. [Go's line reader](https://pkg.go.dev/bufio#Scanner) just stops, and you have to remember to ask it afterwards whether it stopped because of an error. Strata's line reader works like Go's today.

### Rule 5. A failure is never lost by accident

Strata already refuses a call whose failure nobody looks at. These get past it today and become errors:

| Code | Why it loses a failure |
|---|---|
| `let r = write()`, with `r` never used | nobody looks. Today a warning, whose advice is to add `_` to the name, which hides it |
| `let _r = write()`, `let _ = write()` | the same. `_ = write()` is the way to ignore one |
| `var r = write()` and then `r = write()` | the first is gone before anyone looked |
| `both()`, where a failure is inside the tuple or record it gives | a failure is still a failure inside something else |
| `write() catch {}` | a second way to write `_ = write()` |
| `get_size() catch 64` | 64 stands in for the failure, and a size that was left out is still missing |

The last one deserves a word. `get_size()` gives a `?i64`, so what stands in for it has to be a `?i64` as well. 64 is an `i64`, and today it is quietly turned into one. That makes the line look like a default for a missing size, which it is not. `match` says which of the two is meant.

**These are errors, not hints.** So each is refused only where the compiler is certain, and these stay allowed:

- `catch 64` on a plain `i64 ! E`. It says "if that fails, use 64", and it does.
- `err(_) => ...` in a `match`. It says that the reason does not matter.
- `_` for one part, `let (n, _) = both()`. It names what is ignored.
- Keeping the last failure of several tries, where a loop assigns `last` again and again.
- A failure looked at on one path and not on another. The compiler does not follow that.
- Ignoring a `?T` or a `bool`. [Zig](https://ziglang.org/documentation/0.14.1/) refuses to ignore any value. In Strata that would refuse over 800 places, most of them harmless, such as the old value a table gives back. A `bool` that means "it did not work" is mended by giving the function a real failure (section 6), and then this rule covers it.

**What it costs.** The trial compiler counted every such place in `std`, `kit`, `examples` and `tests`:

| | Places |
|---|---|
| `catch {}` | 61, each becoming `_ = ...` |
| a plain value in place of a `?T` | 7, all in tests |
| the other four | none |

It read 1,579 files. It could not look inside 155 of them, the audio code that is being rewritten and what uses it.

## 4. What a message says

A message says what is wrong and where, using the names in the code. It does not guess what was meant, and it does not teach.

| Situation | Message |
|---|---|
| A failure nobody looks at | `the failure of write is never looked at (void ! FileErr)` |
| The last case of rule 5 | `the value in place of a ?i64 is a ?i64, found i64` |
| `try` on a `?T` | `try needs something that can fail, found ?i64` |
| Different failures | `try hands on FileErr, and checked_size fails with LevelErr` |
| `ok(null)` after `ok(n)` | ``ok(n) above has already taken null`` |
| A kind left out | `this match has no arm for err(Busy)` |

Today's last two are vaguer: "duplicate match arm for `ok`", and "needs an arm for the rest of its values". The command line, `check --json` and the editor show the same message at the same place.

## 5. How the pieces meet

Each line was run.

| Together | What happens |
|---|---|
| `match` arm that leaves, with `defer` and `errdefer` | `defer` runs; `errdefer` runs only if what is returned is a failure |
| `ok(null)` with `errdefer` | nothing is undone: finding nothing is a success |
| A failure dealt with by `catch`, with `errdefer` | nothing is undone: the function did not fail |
| `continue` in an arm, inside a loop | that turn's `defer`s run, then the next turn begins |
| `loop try` inside `loop try`, with a label | each leaves the function on a failure; `continue 'outer` works |
| `loop try` in a test | a failure fails the test and names the line |
| `try` or `loop try` inside a `defer` | refused, as today: tidying up cannot leave the function |
| `defer write()` | refused, as today: write `defer _ = write()`, or `defer write() catch \|e\| { ... }` |
| Rule 2 in a function for any `T` | a `?i64` handed through it stays whole |
| Rule 2 with `??T` | one level is settled, as with a check |
| Rule 3 with a number, a text and a large record | the value arrives whole, and a failure is `null` |
| A failure returned from inside `match` inside `if` inside `match` | leaves the function |
| Debug and release | the same |

**Turning one failure into another** stays something you write: `catch |e| return err(LevelErr.BadFile(e))`. Where it is needed often, an ordinary function does it. Doing it automatically would mean that adding a second place for a `FileErr` to a type changes, or breaks, code elsewhere.

**When a new kind of failure is added**, each `match` that lists the kinds is refused until it has an arm for it. In a language where everything is built from source that is a help. A `match` that ends in `err(e) =>` has said that it treats the rest alike.

**What a failure holds.** A kind can hold details: `NotFound(str)` holds a name. Numbers are held whole. A text is only looked at, not kept, so it has to live as long as the failure does. A name the caller passed in does. A name made inside the function that failed does not, unless it is copied somewhere that lasts. The compiler already refuses to return a failure that points into the function's own memory.

## 6. What changes in `std`

Separate from the compiler, and the part with the most to gain.

| Today | Becomes | Why |
|---|---|---|
| `fs.delete_file`, `mkdir`, `rmdir` give `bool` | `void ! FsErr` | when they do not work, nothing says why, and 50 calls do not look at the answer at all |
| `DirIter.next` gives `?DirEntry` | `?DirEntry ! FsErr` | if Windows fails part of the way through a folder, the list just ends and looks complete. **This is a bug today, whatever becomes of the design** |
| `Lines.read_line` gives `?str`, and puts a failure in a field | `?str ! IoErr`, and the field goes | the same trap: a file that could not be read to its end looks like a shorter file |
| `Buffered.flush` gives nothing back | `void ! IoErr`, failing if anything it was given did not get through | a full disk goes unnoticed. The advice to write `defer out.flush()` changes with it: flush before saying that it worked |
| `FsErr.Denied` also means "another program has it open" | a kind of its own, `Busy` | trying again helps for one and never for the other |

`Writer.write_some` stays as it is. It is called for every small piece, and `flush` is the one place to ask. `exists` and `is_dir` stay `bool`: to use a file, open it and see.

**Later, and only after measuring:** keep Windows' own number in a failure `std` does not recognise. It is the difference between "it failed" and something you can look up. It would make an `FsErr` grow from 1 byte to 8, and an open `File` from 16 to 24.

## 7. What is left out, and why

| Left out | Why |
|---|---|
| `?` or `try` to hand on "nothing there" | about 140 places in code that people wrote would use it (773 more are in one generated file). An `if` says it plainly |
| `else` or `orelse` for a missing value | a second way to write a two-line `match` |
| Joining two sets of kinds, `A \| B` | a type with a kind for each says it, and says which step failed |
| Turning failures into each other automatically | section 5 |
| Noting where each failure began | every result would grow. What went wrong, and with which file, tells you more, and `panic` already says where |
| A word for trying again | a loop |
| Exceptions | a function could leave from any line, unmarked |
| Functions handed the rest of the work, as in Gleam | they need closures, which Strata does not have |
| `main` that can fail | the program decides what to tell its user, and what number to end with |

## 8. What the other languages showed

Where a rule above comes from another language, it says so there. The wider lessons:

- **Losing a failure is the real danger.** In [a study of 198 failures](https://www.usenix.org/conference/osdi14/technical-sessions/presentation/yuan) of large systems, [92% of the worst ones](https://blog.acolyer.org/2016/10/06/simple-testing-can-prevent-most-critical-failures/) began with a problem that the program had noticed and then handled badly.
- **A check people can ignore gets ignored.** I ran the same small programs through Rust and Zig. Rust warns when a failure is dropped, says nothing about `let _x = write()`, and nothing about one inside a record. Zig refuses all it sees, even `_ = write()`: its way to ignore one is `catch {}`. [Kotlin](https://kotlinlang.org/docs/unused-return-value-checker.html) has added a checker for this, long after the fact. Rule 5 goes with Zig, on Strata's existing spelling.
- **Tidying up can fail too.** Rust ignores a failure when a file is [closed](https://doc.rust-lang.org/std/fs/struct.File.html) or a [buffer](https://doc.rust-lang.org/std/io/struct.BufWriter.html) is dropped, and its documents warn about it. Go programmers [warn each other](https://www.joeshaw.org/dont-defer-close-on-writable-files/) about the same thing. Hence the change to `flush`.
- **"Nothing" and "failed" should stay apart.** Kotlin's [proposal for a new kind of error](https://github.com/Kotlin/KEEP/blob/main/proposals/KEEP-0441-rich-errors-motivation.md) lists what went wrong with using null for both: you cannot tell which step failed, nor a missing item from an item that is null.
- **Listing kinds has a price.** Swift added failures with exact types and still [advises the general one](https://github.com/swiftlang/swift-evolution/blob/main/proposals/0413-typed-throws.md) for most code, because lists of kinds are hard to change once others rely on them. Strata builds everything from source, so a change shows up at once, everywhere.

## 9. Order of work

1. **The folder listing** in `std`, since it is a bug today.
2. **Rules 1, 2 and 3**, which only accept more. No program changes its meaning.
3. **Rule 5**, with the places it finds changed in the same step, and the messages of section 4.
4. **Rule 4**, then `read_line` and the rest of section 6 on top of it.
5. **REFERENCE.md and SPEC.md**, at each step.

**How to check it.** `python docs/failure-checks.py` runs 51 small programs, and says which today's compiler accepts and refuses. With `--candidate --compiler <file>` it checks one that has the rules. `strata test docs/failure-cases.str --both` holds the behaviour that must stay as it is, all but `reversed`, a mistake made there on purpose, which rule 5 refuses. `docs/failure-measure.py` times five ways to write the same lookup today, and nothing here rests on it.

**What was tried.** The trial compiler gives the answer this design asks for on all 51. A program using rules 1 to 4 together, with numbers, texts and large records, gives the same right results in debug and release. `std`'s own tests pass with it, leaving out those for networks and processes.

**What was not.** The trial takes shortcuts inside the compiler, so it shows that the rules agree with each other, and not how to build them. Speed and program size were not measured. The formatter, the editor and Rails were not taught the new forms. With rules 1 to 4, no file that today's compiler accepts is refused.
