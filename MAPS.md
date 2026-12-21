# Maps in Strata

A design, worked out with the user on 2026-12-20, for `std`'s maps and sets: which kinds there
are, the table each is built on, what a program sees of it, and what it asks of the rest of
`std`. It follows TEXT.md, which settled what may be a key (its decisions 16 and 17).

Strata is an alpha with no users beyond its authors, so this design breaks what it needs to.
Nothing here is built. The measurements were taken with hand-written Strata on the compiler as it
stands, and say what an implementation should reach, not what one has reached.

## What it is for

The aims are TEXT.md's: one way to do a thing; run time and the time to build; power at Strata's
density; easy to guess for a reader, or a model, arriving from another language; the same when
compiling as when running. Two more weigh on maps:

- **What a rule Strata has already can give.** A slice is a view of a run of values. A map whose
  contents are a run of values can be walked, sorted and handed on as a slice, with nothing new.
- **The same answer every run.** A game replays its inputs and a compiler writes the same program
  twice; neither should have to sort a map's keys to get there.

## What came before

`std.map` has two tables that share no code, and `std.set` has a set over each:

- `HashMap[K, V]`: slots of a flag, the key's hash, the key and the value; linear probing; 70 in
  100 full at most; removal by shifting back. Keys are compared and hashed through
  `std.reflect`'s plans.
- `StrMap[V]`: slots of a flag, the key and the value, with no hash kept, and one allocation for
  every key it holds (PERFORMANCE.md, 9).
- Each has three walkers (`keys`, `values`, `entries`), each a type of its own with a `next`: six
  types, and a seventh and eighth for the sets.
- A `HashSet[K]` is a `HashMap[K, u8]`: a byte, and the padding after it, for every key.

How they are used, counted on 2026-12-20:

- In this repository, outside `std.map` and `std.set`: 140 mentions of `StrMap` (126 of them
  `StrMap[i64]`, 137 in `examples/`), 5 of `HashMap`, 4 of `StrSet`. The calls made on them are
  `get` (109), `insert` (101), `free` (100), `contains` (5), `clear` (2). None is walked, and none
  has a key removed.
- 82 of the 94 maps made ask for a first size of 16, which is what they would get unasked.
- These counts say little. `HashMap` came on 2026-12-18 and is two days old; `StrMap` is used
  where an example wanted one. They show what was there to use, not what is wanted.
- Strata3D2, a game and its editor in 424 Strata files beside this repository, uses no map from
  `std`, and that says nothing either: it was written before Strata had maps (the user,
  2026-12-20). What it wrote by hand in their place is the better evidence, and was read:
  - Eight types named `Index`, and nine files that search a sorted list by halving it.
  - The four read are one thing written four ways: a table from a `u64` name to **a place in a
    row kept elsewhere**. `engine/assets/.../identity.str` is a hash table by linear probing from
    an asset's name to its place in the catalog's row of names, built again after the row is put
    in another order. `engine/scene/.../references.str` is a hash table with chains, from a name
    to an entity, "by compact world slot so moving a packed component never breaks a link".
    `editor/.../scene_rows.str` and `engine/ui/.../tree.str` keep a list of `{name, place}` in
    order and halve it.
  - Their keys are `u64` in 11 of the 22 lookups by key found, and other small values in the rest;
    one is text.
  - They give back an error where memory cannot be had or a name comes twice, and do not stop the
    program.
  - Not read: how large they grow, and how often a name looked for is absent.
- `kit/ds/intern` is a table of its own: each different text kept once, numbered in the order it
  first came, the texts in one arena. `kit/ds/lru` is another.

What is slow in them (TEXT.md, "What was checked"): `HashMap[u64, V].get` is 51 instructions and a
call, with three multiplies where one would do; a small table takes two to four times what Rust's
does with the same hash; `StrMap` puts a key in at a third of the speed of `HashMap[str, V]`.

## The design

### The kinds of map

What a program will be used for is not known; what someone arriving from another language expects
to find is ("What was checked"), and so is which shape of table suits which work. `std` has one
map for each kind of work, and each says in its comment what it is for.

| | Its shape | Best at | For |
| --- | --- | --- | --- |
| `HashMap[K, V]` | entries in a row, in the order put, with buckets beside them | being walked; room; no weak side in a table of ordinary size | the map to reach for |
| `LinearMap[K, V]` | slots holding key and value, searched by linear probing | finding a key that is there, in a table too large for the caches | a join, a grouping, a cache |
| `SwissMap[K, V]` | groups of eight slots under a word of control bytes | telling that a key is absent; putting | a table of names being filled; "have I seen this" |
| `BTreeMap[K, V]` | a B-tree | its keys in order, and a range of them | when the order of the keys is the point |
| `StrMap[V]` | `HashMap[str, V]` owning copies of its keys | | a key that would not outlive its place |
| `HashSet[K]`, `StrSet`, `BTreeSet[K]` | their map, to nothing | | |

`HashMap` is the plain one, and the sets and `StrMap` are built on it alone: three tables each
with a set, an owning map and an owning set would be twelve types. The three hash maps have the
same functions wherever the shape allows, so that one is changed for another by its name.

Which shape wins at what, as measured ("What was checked"):

| The work | Best | Next |
| --- | --- | --- |
| Keys mostly found, in a table too large for the caches | `LinearMap` | `HashMap` for numbers, `SwissMap` for text |
| Keys put in and often absent | `SwissMap` | `HashMap` |
| Walked; the order matters; the contents wanted as a row; room | `HashMap` | `SwissMap` |
| A table that fits the caches, keys found | level between all three | |

The rest of this section is `HashMap`, the sets and `StrMap`, but where it says otherwise. The
other two tables, shortly:

- **`LinearMap`** is what `std` has today with its overheads out. It is the shape databases use
  for grouping and joining, which is keys mostly found in a large table: ClickHouse's table is
  of this kind, and DuckDB's keeps a byte or two of the hash in the slot beside a pointer
  ("Sources"). A slot holds a flag, the key
  and the value, and the key's hash where hashing is costly, as for text. A key's first slot
  comes from the top bits of its hash, and the next is tried while one is taken. A key taken
  out has the ones after it moved back, so nothing is left behind. At most 70 in 100 full.
- **`SwissMap`** is Go's map since 1.24 and near Rust's and Zig's. Slots are in groups of eight,
  each group under one word of eight control bytes: 0 for an empty slot, or a set top bit and
  seven bits of the key's hash. A group is searched as one number, eight bytes at once, and a
  search ends at a group with an empty slot. A key taken out leaves its slot empty when its
  group has another empty one, and a marker when it has not, since a search that went past the
  group must still go past it; the table is built again, at the same size or twice it, when keys
  and markers together fill it. At most seven in eight full.

### `HashMap`: its shape

The keys and values are kept one after another, in the order they were put, as a run of records.
Beside them is a table of buckets, eight bytes each, that finds a record by its key:

```
entries   [ {key, value} {key, value} {key, value} ... ]      in the order put; len of them
buckets   [ 0 | tag,3 | 0 | 0 | tag,1 | tag,2 | 0 | ... ]     a power of two of them
```

A bucket is 0 when empty. Otherwise it holds the top 32 bits of the key's hash and which entry
(one more than its place). A key's first bucket comes from the top bits of its hash, and the next
is tried while the one before is taken (linear probing). Looking for a key reads buckets until one
has the same 32 bits, then reads that entry and compares the key; an empty bucket says the key is
absent.

A bucket's first place can be read back out of the bucket itself, so the table of buckets grows
without reading or hashing any key, and no hash is kept beside the keys. The entries grow as a
`Vec` does.

This is the shape of Python's `dict` since 3.6, of Zig's `ArrayHashMap`, of Rust's `indexmap` and
of C++'s `ankerl::unordered_dense`; C#'s `Dictionary` is near it.

### What a program sees

- **The order is the program's own.** Entries are in the order their keys were first put, until
  a call that rearranges them, and only two do: `remove` moves the last entry into the gap, so
  A, B, C, D with B taken out is A, D, C; and `sort` puts them in the order asked. Putting a key
  that is there, `remove_in_order` and `retain` keep the order of what is left. Whatever the
  calls, the same calls give the same order on every run and every machine. Nothing about the
  hash shows.
- **Its contents are a slice.** `m.entries()` is a `[]Entry[K, V]`, a view like `Vec.slice()`:
  walked with `loop`, indexed, its values changed in place, passed to any function over a slice.
  The six walker types go.
- **Through that slice the values may be changed, and nothing else.** A key changed through it,
  or the entries put in another order through it (`sort.quicksort(m.entries(), cmp)`), leaves
  the buckets pointing at the wrong entries. Strata has no slice that can be read and not
  written, so the type cannot forbid it; `m.sort` is the way to reorder. The map can tell,
  though, and at no cost: a bucket holds 32 bits of its key's hash, so when a search finds those
  bits right and the key wrong, which honest keys do once in four thousand million, the map
  hashes the entry it found, and if that does not match the bucket it stops the program saying
  that its entries were changed behind it. This is in every build, not `--debug` alone.
- **Every key has a place,** its index in that slice, which `index_of` gives. A map that is only
  put to is also a numbering of its keys in the order they came, which is what an interner is.
- **Taking a key out moves the last entry into its place.** That is `remove`, and costs the same
  whatever the size. `remove_in_order` keeps the order and costs the entries after it.

### Views, and what ends them

One rule, said once, for everything a `HashMap` hands out:

| Handed out | Ended by | Not ended by |
| --- | --- | --- |
| The slice from `entries()`; a pointer from `get_ptr` or `get_or_insert` | any call that may move, reorder or drop entries: `insert` or `get_or_insert` of a key not yet there, `extend`, `reserve`, `try_reserve`, `remove`, `remove_in_order`, `retain`, `sort`, `clear`, `free` | `get`, `get_ptr`, `contains`, `index_of`, `insert` of a key that is there, changing a value |
| A key's place, from `index_of` | `remove` (for the key taken out, and for the last entry, which moves), `remove_in_order` and `retain` (for every entry after one taken out), `sort`, `clear`, `free` | growing: a place outlives `insert`, `extend` and `reserve`, which a pointer does not |
| In a `StrMap` or `StrSet`, the text of a key (`entries()[i].key`, `items()[i]`) | taking any key out (`remove`, `remove_in_order`, `retain`), `clear`, `free`: the keys left may be copied to new blocks | putting keys in: a key's bytes are never moved by it |

`LinearMap` and `SwissMap` hand out only pointers, and any call that puts a key in or takes one
out ends them. None of this is checked: a view is a slice or a pointer like any other.

### The functions

The same on all three hash maps unless marked, so that one is changed for another by its name.
Where `Vec` has a function for the same thing, the name and the form are `Vec`'s.

```strata
up type Entry[K, V] = { key: K, value: V }

// Making, and room. As Vec: nothing is allocated until the first key.
HashMap.new[K, V](alloc) -> HashMap[K, V]
HashMap.with_capacity[K, V](alloc, n) -> HashMap[K, V]
HashMap.new_fast[K, V](alloc) -> HashMap[K, V]        // the quick hash; see "The hash"
m.reserve(more)        m.try_reserve(more) -> void ! mem.AllocError
m.capacity() -> i64    m.len() -> i64    m.is_empty() -> bool
m.clear()              m.free()

// One key.
m.insert(key, value) -> ?V                            // the value it replaced
m.get(key) -> ?V
m.get_ptr(key) -> ?*V                                 // a view, to change in place
m.get_or_insert(key, value) -> *V                     // one search: counting, making on first use
m.contains(key) -> bool
m.remove(key) -> ?V

// All of them.
loop e in m.entries() { ... e.key ... e.value ... }   // the same line on all three
m.extend(items: []Entry[K, V])                        // each put in, as insert
m.retain(keep: fn(Entry[K, V]) -> bool)

// HashMap alone: its contents are a row.
m.entries() -> []Entry[K, V]                          // a slice, in the order put
m.index_of(key) -> ?i64
m.remove_in_order(key) -> ?V                          // costs the entries after it
m.sort(cmp: fn(Entry[K, V], Entry[K, V]) -> i64)      // as std.sort takes it; the buckets rebuilt
```

- **Walking.** `loop` takes a slice, or any type with a `next` that gives `?T`, so
  `loop e in m.entries()` is the same line whether `entries()` is `HashMap`'s slice or a walker
  from `LinearMap` or `SwissMap` (tried, "What was checked"). There is no `keys()` and no
  `values()`: an entry has both, and one way is enough.
- **A copy, a join, a map from a list** are all `extend`. A copy of a `HashMap` is
  `with_capacity` and `extend(m.entries())`; a map from a list of pairs is `extend(pairs)`.
  `Vec` has no `clone` either.
- **`get_or_insert(key, value)` works out `value` whether or not the key is there,** as any call
  works out what it is given. For a value that is cheap to make, a count's zero or an empty
  `Vec`, that is the whole of it. For one that is costly, `get_ptr` first and `insert` if it gave
  nothing: two searches, and nothing made for no reason. Zig's `getOrPut`, which gives the place
  unfilled for the caller to fill, was not taken: it hands out memory with nothing in it.
- **Whether two maps hold the same** is `a.eq(&b)`: the same keys, each with an equal value,
  whatever order they were put in. It is not `==`, which refuses a map today for the allocator
  in it, as it refuses a `Vec`. The name is the one M361 gives the same question of two slices,
  `algo.eq`.
- **`StrMap[V]`** has `HashMap`'s functions with `str` for `K`, and copies a key only when it is
  new. Its `reserve` and `try_reserve` take the bytes of the keys to come as well as their
  number ("A map that owns its keys").
- **`HashSet[K]` and `StrSet`:** `insert(key) -> bool` (whether it was new), `contains`,
  `remove(key) -> bool`, `items() -> []K` in the order put, `index_of`, `remove_in_order`,
  `sort(cmp: fn(K, K) -> i64)`, `extend(items: []K)`, `retain`, the room functions, and
  `union_with`, `intersect_with`, `difference_with`, `is_subset` as today. `to_vec` and `iter`
  go: `items()` is a slice.
- **`BTreeMap[K, V]`:** `new(alloc, cmp: fn(K, K) -> i64)`; the one-key functions above;
  `first()` and `last()`, each a `?Entry[K, V]`; `entries()`, a walker in the order of the keys;
  `range(from, to)`, a walker over the keys from `from` up to and not including `to`, as `a..b`
  is; `retain`, `len`, `is_empty`, `clear`, `free`. `BTreeSet[K]` likewise. Two keys are the same
  key when `cmp` gives 0 for them, whatever `==` says: under `str.compare_ignore_case`, `"Abc"`
  and `"abc"` are one key, and the one put first is the one kept.
- **Out of memory** stops the program (A1), in all but `try_reserve`: a program that would rather
  be told reserves first, as with a `Vec`, and then nothing after can fail.

### Keys

What may be a key is what `==` compares (TEXT.md, 16 and 17): numbers, `bool`, pointers by their
address, `str` and any `distinct` type made from a slice by their contents, and arrays, records,
tuples, choices and optionals of those. A slice is not a key.

A map holds its keys by value. A key that is a view (a `str`, a `distinct` slice) must **stay
alive and stay unchanged** for as long as it is in the map: bytes changed under a key leave it
where its old hash put it, and it is not found again. The map's comment says so. `StrMap` is for
when a key would not stay. This is the programmer's to mind (TEXT.md, decision 18), and
`--debug` builds help: every map keeps each key's hash there, and compares it with the key when
the map grows, sorts, loses a key or is freed, stopping the program on one that has changed. A
`BTreeMap` checks there that its keys are still in order. A key freed under a map is use after
free, which the heap of `--debug` builds and `rails` catch as they catch any other.

A key must be equal to itself. A `f64` that is not a number (NaN) is not, by `==`'s own rule, so
such a key is put in again each time and never found: tried, and two puts of one NaN made two
keys and `get` gave nothing. The rule that what `==` compares may be a key is kept whole, floats
with it, and `--debug` builds stop the program when a key is put that is not equal to itself.
The two zeros, which are equal, are found one by the other today.

### A map that owns its keys

`StrMap[V]` copies each new key into blocks of its own and holds a view of the copy. A block is
filled from its start, the first small and each after it twice the size up to 64 KiB, so a key
costs no allocation of its own. `StrSet` is `StrMap[void]`.

A key taken out leaves its bytes behind in the block. When more than half of the bytes held are
left behind, the map copies the keys still in it into new blocks and gives the old ones back,
which walking the entries makes one loop. `clear` and `free` give every block back. So the text
of a key lasts until a key is next taken out, and no longer ("Views, and what ends them").

A key too long for what is left of a block starts a new block, and a key longer than a block has
one of its own, of its own size.

`reserve` and `try_reserve` on a `StrMap` or `StrSet` take two counts, the keys to come and the
bytes of them: `m.try_reserve(more, key_bytes)`. With one count the map could not promise that
nothing after would allocate, which is what reserving is for.

`kit/ds/intern`'s interner is a `StrSet` by another name: `intern(s)` is an insert followed by
`index_of`, `text(name)` is `items()[name]`. It becomes that, or goes, when the kits are brought
into line ("What must change").

### Sets

`HashSet[K]` is a `HashMap[K, void]` and `StrSet` a `StrMap[void]`: a field of type `void` takes
no room, so a set's entry is its key and nothing else. They stay as types of their own for the
functions that are a set's (`union_with`, `intersect_with`, `difference_with`, `is_subset`).

### The hash

A table takes a hash's **top** bits. What `std.reflect` gives after its last multiply is good
there, so the finish that made the low bits good goes: a key of one number is hashed, by the
quick hash, with one multiply.

**Every plain map is keyed.** `HashMap`, `StrMap` and the sets hash under a key taken at random
when the program starts, with SipHash-1-3, so that keys sent from outside cannot be made to
collide and nobody has to remember to ask. The order of a `HashMap` does not come from its hash,
so the key changes nothing a program sees: the same calls give the same order on every run.

**The quick hash is had by asking.** `HashMap.new_fast` hashes quickly, and that map turns keyed
by itself: it counts how far a new key is put from its first bucket, and past a bound that an
honest set of keys does not reach it builds its buckets again with the keyed hash. Nothing a
program sees changes. An attacker who keeps every search just under the bound slows the map by
that bound and no more. It costs a second way to hash inside the map, one comparison where a key
is put, and a bound to be got right. Not built and not measured.

So no map is ever open. What the keyed hash costs, measured with a SipHash-1-3 written out for
short keys, which is what Rust uses:

| A thousand keys, entries in a row | Put | Found | Absent |
| --- | --- | --- | --- |
| Text of 20 bytes, the quick hash | 33 to 38 | 26 | 22 |
| Text of 20 bytes, SipHash-1-3 | 37 to 44 | 30 | 24 |
| `u64`, one multiply | 21 to 23 | 12 | 11 |
| `u64`, SipHash-1-3 | 28 | 23 | 19 |

- **For text it is nearly free,** a seventh on finding a key: hashing 20 bytes takes 12 ns keyed
  against 10 unkeyed. Text is what keys from outside nearly always are.
- **For a number it doubles** the time in a table that fits the caches (8 ns against 1 for the
  hash alone). A map of numbers that is run hot is what `new_fast` is for.
- The key is one for the whole program, taken from the system once (`rand.secure_u64()`, M360).
  When compiling there is no such source and a fixed key is used; nothing seen differs.
- `LinearMap` and `SwissMap` keep the quick hash, since their order is the hash's and a key would
  change it from run to run. Their comments say they are not for keys from outside.

This takes the place of STD_NET_FILES.md's decision 12 of 2026-12-17, maps unseeded unless
`new_seeded` is asked for. Its reason was that an unseeded map is walked in the same order on
every run, which no longer turns on the hash; and under it a program whose keys come from outside
had to know to ask, and one that forgot was open with nothing to say so.

### Growing, room and limits

- The buckets are at most three in four full, and double. The entries double. Neither shrinks;
  `clear` keeps both.
- A map of a million `u64` keys to `i64` takes 33 bytes a key, where today's takes 67. Of text
  keys held as views, 41 where today's takes 83.
- While it grows a map holds the old run of entries and the new, as any table that keeps its
  values in place does.
- A bucket has 32 bits for the place of its entry, so a map holds fewer than 2^32 keys, and stops
  the program past that. This is a limit of the buckets as first built, not of what a program
  sees: wider buckets for a larger map change nothing outside. Narrower ones for a small map
  (two bytes of place under 65,536 keys, as Python and Zig do) are open in the same way.
- Out of memory stops the program, as everywhere in `std` (A1); `try_reserve` is for a program
  that would rather be told.

### Threads and checks

A map is used from one thread at a time. `--debug` builds stop the program when two threads are
in one map at once, as today. The count of changes that today's walkers check goes with them: a
slice of entries is a view like any other and is not checked.

### What a map is not

- **Not sorted by key.** `m.sort` puts the entries in an order once; a map kept in order as keys
  come is a tree (`kit/ds/btree`).
- **Not shared between threads.** A program puts a lock around one.
- **Not the table for a fixed set of names known when compiling.** That is `match` on text, which
  the pattern design builds as a perfect hash (TEXT.md: 6 ns against 17 to 27 for a map).
- **Not the fastest at two things:** finding a key that is there in a table too large for the
  caches, where slots are, and telling that a key is absent, where groups are.

### A map sorted by key

`kit/ds/btree` is a B-tree from `i64` to `i64` only, with no way to take a key out and no walk
over a range of keys; nothing uses it. Moved in properly it is:

- **`BTreeMap[K, V]` and `BTreeSet[K]`,** any key and value.
- **The order given as a function,** `cmp: fn(K, K) -> i64`, when the map is made. That is how
  `std` already takes an order (18 functions, `std.sort` among them; `std.heap` alone takes
  `less: fn(T, T) -> bool`, and should be brought into line). Text gives `str.compare`. Whether an
  order can be had from a type with nothing written, as `==` is, belongs to `std.reflect`'s
  redesign and is not asked for here.
- **Taking a key out; the first and the last; a walk from one key to another.**

How the habit carries over. In Rust a `BTreeMap` is reached for on three grounds, and here they
come apart:

- *The same order every run.* Here the hash map of entries in a row gives that, at a hash map's
  speed. A B-tree is not needed for it.
- *The keys in sorted order, or a range of them, or the least and greatest.* This is what a
  B-tree is for, here as there.
- *A key that can be ordered but not hashed.* Here anything `==` compares can be hashed, so this
  ground falls away.

What it costs, timed on 2026-12-20 with `kit/ds/btree` as it is, nanoseconds an operation, beside
two of the hash tables run in the same minutes:

| | Put | Found | Absent | Walk |
| --- | --- | --- | --- | --- |
| B-tree, a thousand keys | 93 to 96 | 49 to 59 | 43 to 44 | 4.4 |
| Slots; entries in a row | 28; 26 | 12; 12 | 13; 12 | 6.1; 0.6 |
| B-tree, a million | 311 to 393 | 251 to 293 | 269 to 359 | 15 to 17 |
| Slots; entries in a row | 85 to 91; 62 to 67 | 48 to 51; 67 to 78 | 48; 36 to 42 | 9; 1.0 to 1.4 |

Four to five times a hash map to find a key. It is for when the order is the point.

### What each says of itself

Drafts of the comments, to be made exact when the code is written.

```strata
/// A map from `K` to `V`. The one to reach for.
///
/// Good at: being walked, which is walking a slice; small room; no weak side in a table of any
/// ordinary size. For: any map with no reason to be another kind, and every map that is walked,
/// or whose order matters, or whose keys want numbering.
/// Not the best at: finding a key in a table too large for the caches (`LinearMap`), nor at
/// telling that a key is absent (`SwissMap`).
///
/// Promises:
/// - Its entries are in the order their keys were first put, until `remove` or `sort`. The same
///   calls give the same order on every run and every machine. Putting a key that is there
///   keeps its place.
/// - `remove` moves the last entry into the place of the one taken out. `remove_in_order` and
///   `retain` keep the order and cost the entries after.
/// - `entries()`, `get_ptr` and `get_or_insert` give views. They end at any call that adds a
///   key, takes one out, sorts, reserves, clears or frees. Changing a value does not end them.
///   A place from `index_of` outlives growing, and ends when a key is taken out or at a sort.
/// - Through `entries()` a value may be changed. A key may not, nor the order: use `sort`. The
///   map stops the program when a search meets entries changed behind it.
/// - A key is held by value. A key that is itself a view (a `str`) must stay alive and stay
///   unchanged while it is in the map; `StrMap` is for when it would not.
/// - A key must be equal to itself: a NaN is never found again. `--debug` builds stop on one,
///   and on a key found changed when the map grows, sorts, loses a key or is freed.
/// - It allocates nothing until its first key, and then only from the allocator it was made
///   with. Out of memory stops the program, but in `try_reserve`.
/// - It is used from one thread at a time. `--debug` builds stop the program otherwise.
/// - It holds fewer than 2^32 keys.
/// - Its keys are hashed under a key chosen at random when the program starts, so keys sent
///   from outside cannot be made to collide. Made with `new_fast` it hashes quickly instead,
///   twice as fast for a key that is a number, and turns to the keyed hash by itself if its
///   searches grow long. The order is the same either way, and on every run.
/// Does not promise: which hash it uses.
up type HashMap[K, V] = { ... }

/// A map from `K` to `V` for a large table in which keys are mostly found.
///
/// Good at: finding a key that is there, which reads one place however large the table. For: a
/// join, a grouping, a cache, of more keys than the caches hold.
/// Not good at: being walked, which reads every slot, full or empty; room, half again
/// `HashMap`'s and nearly twice it where a value is large. In a table that fits the caches it is
/// no faster than `HashMap`.
///
/// Promises:
/// - Taking a key out leaves no marker behind: a table that has had many keys taken out is as
///   fast as one that has not.
/// - `get_ptr` is a view. It ends when a key is added or taken out.
/// - A walk gives the same order on every run and every machine for the same calls.
/// - Keys, allocation and threads as `HashMap`.
/// Does not promise: what that order is, nor that the next version of Strata gives the same.
/// Not for keys that come from outside the program: see `HashMap`.
up type LinearMap[K, V] = { ... }

/// A map from `K` to `V` for keys that are put in and often not there.
///
/// Good at: telling that a key is absent, two to three times sooner than the others in a large
/// table; putting; room. For: a table of names being filled, the question "have I seen this".
/// Not good at: finding a key that is there in a table too large for the caches, which reads
/// two places; being walked.
///
/// Promises:
/// - `get_ptr` is a view. It ends when a key is added or taken out.
/// - A walk gives the same order on every run and every machine for the same calls.
/// - Keys, allocation and threads as `HashMap`.
/// Does not promise: what that order is, nor that the next version of Strata gives the same.
/// Not for keys that come from outside the program: see `HashMap`.
/// Costs to know: a key taken out may leave a marker. Many of them slow the telling of an absent
/// key (by about half, measured) until the map rebuilds itself, which it does unasked and which
/// costs the whole table once.
up type SwissMap[K, V] = { ... }

/// A map from `K` to `V` kept sorted by key.
///
/// Good at: its keys in order, a range of them, the least and the greatest. For: when the order
/// of the keys is the point.
/// Not good at: finding one key, four to five times a hash map's cost. For the same order every
/// run and no more, `HashMap` gives it.
///
/// Promises:
/// - A walk gives the keys in the order `cmp` gives, least first.
/// - Two keys are one key when `cmp` gives 0 for them, whatever `==` says of them.
/// - `cmp` is asked of two keys and must say the same of them every time, and agree with itself
///   (if a is before b and b before c, a is before c). It is not checked.
/// - Finding, putting and taking out cost in step with the number of digits in the count of
///   keys, never with the count.
/// - Keys, allocation and threads as `HashMap`.
up type BTreeMap[K, V] = { ... }
```

Not yet known, and so not yet in a comment: what a view of a `BTreeMap` survives.

### What `std.reflect`'s redesign must keep true

Added to TEXT.md's three, and met by REFLECT.md ("What it keeps true for TEXT.md and MAPS.md"):

4. For a key that is one number, `==` is one comparison and the hash one multiply, both written
   in line where the map uses them, with no call and no key handed over by its address.
5. A hash's top bits are the good ones.
6. Nothing outside the module that hashes (`std.hash`, by REFLECT.md) and `std.map` depends on
   which hash it is.

## What must change

None of it is begun.

- **`std/map.str`,** written again. `HashMap` as entries in a row, with `Entry[K, V]` and the
  functions above; `StrMap` over it with the blocks for its keys; `LinearMap` and `SwissMap`
  beside it with the same functions. The six walker types of today, `HashSlot`, `Entry[V]` and
  `StrMap`'s own table go. Taking the overheads out of today's table (one multiply, the place
  from the hash's top bits, the search written in line) is `LinearMap`.
- **`std/set.str`:** the sets over `void`; `items()` in place of `iter()` and `to_vec`.
- **A sorted map,** `BTreeMap` in `std.map` and `BTreeSet` in `std.set`, where a reader looks
  for a map and a set, moved from `kit/ds/btree` and made to
  take any key and value, a `cmp`, taking a key out, and a walk over a range.
- **`std/reflect.str`:** requirements 4 to 6, with its redesign, and a keyed hash beside the
  quick one.
- **`std/hash.str`:** SipHash-1-3 for short keys. **`std/rand.str`:** the system's randomness
  (M360), for the program's key.
- **The checks of `--debug` builds:** each key's hash kept and compared when a map grows, sorts,
  loses a key or is freed; a key put that is not equal to itself; a `BTreeMap`'s keys in order.
- **Callers.** `new(alloc, 16)` becomes `new(alloc)`, 82 places; the other 12 ask for 4, 8 or
  32 and do the same or call `with_capacity`. No caller was found that walks a map or takes a key
  out of one, so nothing else should move.
- **The kits, brought into line** as work and not as a question: `new(alloc, 16)` becomes
  `new(alloc)`, a walk becomes `entries()`, `kit/ds/intern` becomes a `StrSet` or goes,
  `kit/ds/btree` moves into `std`, and `kit/ds/lru`, a table of its own today, is built on
  `HashMap` where that serves it.
- **PERFORMANCE.md, 9** (an allocation a key) is answered by the blocks; **REFERENCE.md** and
  **SPEC.md** where they list `std.map` and `std.set`; **ROADMAP.md**, M361, whose `new_seeded`
  gives way to decision 8.

## Decisions

Decided by the user on 2026-12-20, but where one says otherwise.

1. **`std` offers all three hash tables:** slots holding key and value; groups under a word of
   control bytes; entries in a row with buckets beside them. Each is best at one kind of work
   ("The kinds of map"), what a program will be used for is not known, and a thing that is
   not there is never thought of. None is turned down.
2. **A map kept sorted by key is moved into `std` properly,** if it is what people reach for
   often. `kit/ds/btree` is the start of it. What "properly" asks, and how the habit of Rust's
   `BTreeMap` carries over, is under "A map sorted by key".
3. **Beyond those, the kinds that fit Strata and that most users would expect.** By the table of
   twelve languages that is a hash map and a hash set (all), a map that keeps the order put (7),
   and a map sorted by key (6), which 1 and 2 already give. A map shared between threads is in
   three and a table fixed when compiling in two; neither is "most".
4. **A linked list threaded through a slab:** a slab of slots that keep their index, and through
   them a list, by index, of the ones that are ready. The user's, wanted, and shown by
   `solworker`. It is not a map and is not designed here ("Beside maps").
5. **Entries in a row is the plain `HashMap`.** `HashSet`, `StrMap` and `StrSet` are built on it.
   The other two are maps only, under names that say their work, and get no sets or owning forms
   of their own until one is asked for: three tables each with a set, an owning map and an owning
   set would be twelve types.
6. **The three have the same functions** wherever the shape allows, so that one is changed for
   another by changing its name. What only one can give (its contents as a slice, a key's place)
   is that one's alone.
7. **Each one's comment says what it is good at, what it is for, and what it promises.** This is
   the rule Strata has already, that what a thing guarantees is said in its comment, and here it
   is also how a reader chooses between three. Drafts are under "What each says of itself".
8. **Every plain map is keyed, and the quick one is had by asking.** `HashMap`, `StrMap` and the
   sets hash under a key taken at random when the program starts, so keys sent from outside
   cannot be made to collide, and nobody has to remember to ask. `new_fast` gives the quick hash
   for a program that wants the speed, and that map turns keyed by itself if its searches grow
   long. The order of neither is touched. This takes the place of STD_NET_FILES.md's decision
   12 (unseeded unless asked), which was made before the order stopped being the hash's.
9. **`remove` is the quick one on every map.** On a `HashMap` it moves the last entry into the
   gap, and `remove_in_order` keeps the order and costs the entries after it. Left to Claude by
   the user. Chosen because taking a key out of a map costs the same at any size in every
   language a user comes from, and because the three maps are changed one for another by name,
   which a `remove` that costs in step with the size on one of them would break. `Vec` has it
   the other way (`remove` keeps the order, `swap_remove` is quick), and there the guess runs the
   other way too. The sets follow their map.
10. **The names:** `LinearMap`, `SwissMap` and `new_fast`. Left to Claude by the user. `LinearMap`
    for slots searched by linear probing; `SwissMap` for the shape Go, Rust and Abseil know by
    that name; `new_fast` beside `new` and `with_capacity`. `BTreeMap` and `BTreeSet` as Rust has
    them.
11. **Settled by what `std` does already,** the user having asked to be brought only what is a
    real choice. Listed so that each can be turned over:
    - **Names and forms are `Vec`'s** where `Vec` has the thing: `new(alloc)`, `with_capacity`,
      `reserve`, `try_reserve`, `capacity`, `extend`, `retain`, `clear`, `free`. The rest are as
      other languages have them: `insert`, `get`, `remove`, `contains`.
    - **One way to walk:** `entries()`. No `keys()`, no `values()`.
    - **No `clone`:** a copy is `extend`, as with a `Vec`.
    - **Out of memory stops the program** but in `try_reserve` (A1).
    - **No syntax for maps** is added.
    - Two shapes were tried and are not put forward: entries in a row with groups beside them (no
      better than buckets but in room, and slower in a large table), and the keys in one row with
      the values in another, as Zig's `ArrayHashMap` has them (slower to find a key).

## Beside maps: a linked list through a slab

Wanted by the user (decision 4), not a map, and not designed here. What is known of it:

What the user means by it is in `solworker`, a job scheduler in Rust beside this repository
(`src/execution/group/members.rs`, read in full on 2026-12-20). A group's members are kept so:

- **A slab in pages.** 64 slots a page, the free ones a word of 64 bits searched by counting its
  trailing zeros. A page never moves, so a slot's index is good for as long as the slot is, and
  an empty page is given back. A directory holds the pages; pages with room are on a list, and
  directory places with no page on another.
- **Each slot counts its uses** (a generation), and each page has a number of its own, so a key
  to a slot that has since been given to another member is refused.
- **Through the slots, a list of the members that are ready,** linked both ways by index, its
  first and last kept beside the slab. A member made ready is put on the end; one made unready
  is taken out from wherever it is; the next to run is taken from the front. All three cost the
  same whatever the number. A flag in the slot says whether it is on the list.
- **A second list through the same slots,** one way, of slots reserved and not yet filled.
- **Room is made before the lock is taken** and put in under it, so nothing is allocated while
  the lock is held.

So the list is not of the free slots, as this section first said. It is an order over some of
the slab's members, a queue of the ready, which any member joins and leaves in constant time.

What it buys, beyond that: a link is an index where a pointer would be eight bytes and would
pin the slab in place; one slab carries several lists, and one member may sit on two; and
nothing in it names a place in memory.

Strata's code is already written this way, by hand each time:

- `kit/jobs/runtime`, Strata's own job system, has the same thing: its record holds `gen`,
  `next` ("ready-band link or free-list link") and `prev` ("ready-band back link (O(1)
  unlink)").
- `kit/ds/lru`'s node is linked both ways through a pool, with a table beside it. `kit/ui/layout`,
  `kit/audio/graph` and Strata3D2's scene hierarchy make five linked both ways.
- Counted on 2026-12-20, record types with a `next` field: 47 linked by index against 6 by
  pointer in this repository, 8 against none in Strata3D2.

What is there now for the slab, and overlaps:

- `std.pool`, `Pool[T]`: slots with a list of free ones and handles that carry a generation, in
  four vectors that move as they grow. No file uses it.
- `kit/ds/slotmap`, `SlotMap[V]`: the same handles, with the values kept together so that
  walking them is walking a slice. No file uses it.

Two things that are nearly one, and neither has the list. The language has what a list written
once would need: `offsetof(S, field)` says where a record's links are. Not designed here: whether
the slab is in pages that never move, as `solworker`'s, or is `Pool`; whether the links are
fields of the user's record or of a node wrapped round it; whether making room apart from using
it is part of it. It wants its own look, with the other containers and not with maps.

## Still to decide

Nothing of maps. What stood here is sorted below by what kind of thing it is.

## Left for later

Not open questions: none is needed for the design to stand, and none is closed off by it.

- **The linked list through a slab,** with `std.pool` and `kit/ds/slotmap`: a design of its
  own (the section above). The user wants it; it is not begun.
- **What Strata3D2's indexes would want of a map,** a look that was only begun: their sizes,
  how often a name is absent, and whether a map that gives a place would serve them or whether
  they want the row to stay their own and the map to be only the index.

## Settled by the rule, and to measure when it is built

Choices of how, by REFLECT.md's rule, none asked of the user.

- **The search of `SwissMap`'s groups is written a word at a time first,** as it was for the
  measurements, and its insides change when vectors land (M390, M393) with no signature
  changing. TEXT.md has the same for its searches.
- **A keyed hash over a type's plan, for keys of any type,** is REFLECT.md's: `hash.of[T]` in
  `std.hash`, its keyed form beside it, and SipHash-1-3 written for short keys. M360 and M361
  are not begun, so nothing built stands in the way; M361's `new_seeded` gives way to
  decision 8.
- **The bound past which a quick map turns keyed** is a figure, set by measuring when it is
  built.
- **To measure when it is built:** the real `HashMap` through `std.reflect` against the
  hand-written figures here; from how many keys buckets beat a search of the entries alone (Zig
  keeps none under nine); `SwissMap` with text keys taken out and put back; keys that are large
  nested values and `distinct` slices of them; four buckets compared at once (Ankerl, below)
  when M390 and M393 land.

## What was checked

### What a user arriving from another language would expect

What Strata will be used for is not known. What someone arriving from another language expects
to be there is (the user, 2026-12-20), and it is the better measure of what `std` should have.
From memory unless marked, and by behaviour, which is what a user sees:

| | A hash map and set | Kept in the order put | Kept sorted by key | Others in the standard library |
| --- | --- | --- | --- | --- |
| C++ | `unordered_map`, `unordered_set` | no | `map`, `set`; `flat_map` (C++23) | multimaps |
| Rust | `HashMap`, `HashSet` | no (the `indexmap` crate) | `BTreeMap`, `BTreeSet` | |
| Go | `map`, built in; no set | no | no | `sync.Map` |
| Zig | `HashMap`, `AutoHashMap`, `StringHashMap` | `ArrayHashMap` and its kin | no | `StaticStringMap` (built when compiling), `EnumMap`, `BufMap` |
| Odin | `map`, built in; no set | no | `rbtree`, `avl` (read) | `lru`, `handle_map` (read) |
| Java | `HashMap`, `HashSet` | `LinkedHashMap`, `LinkedHashSet` | `TreeMap`, `TreeSet` | `ConcurrentHashMap`, `EnumMap`, `WeakHashMap`, `IdentityHashMap` |
| C# | `Dictionary`, `HashSet` | `OrderedDictionary<K, V>` (.NET 9, read) | `SortedDictionary`, `SortedSet`, `SortedList` | `ConcurrentDictionary`, `FrozenDictionary` |
| Swift | `Dictionary`, `Set` | no (Apple's collections package) | no | |
| Nim | `Table`, `HashSet` | `OrderedTable`, `OrderedSet` | no | `CountTable` |
| Python | `dict`, `set` | **`dict` is** | no | `defaultdict`, `Counter`, `frozenset` |
| JavaScript | `Map`, `Set` | **`Map` and `Set` are** | no | `WeakMap` |
| Kotlin | `mutableMapOf`, `mutableSetOf` | **the default is** | `sortedMapOf` | Java's |

What follows from it:

- **Everyone expects a hash map and a hash set.** Go and Odin alone have no set.
- **Nobody is offered a choice of table.** No standard library has a user choose slots or groups.
  Rust, Go and Zig each changed theirs underneath and no program changed. A user sees what a map
  promises (its order, what a view of it survives, what a call costs), and how it is laid out is
  the library's own business. So slots against groups is not a question of what is available. It
  is a question of how the one hash map is built, and can be answered again later with nothing
  broken.
- **Order is where languages split, and it is seen.** In five of the twelve a map keeps the
  order put, by default (Python, JavaScript, Kotlin) or by a named type (Java, C#, Zig, Nim). In
  the rest it does not, and Go goes out of its way to make the order differ from run to run.
  Someone from the first group expects the order; someone from the second expects nothing and is
  not hurt by getting one.
- **A map kept sorted by key** is in five (C++, Rust, Java, C#, Kotlin) and in Odin's containers.
  Strata has `kit/ds/btree`, from `i64` to `i64` only.
- **Text keys get a name of their own** in Zig (`StringHashMap`), as `StrMap` is here.
- **A table fixed when compiling** is in Zig and C#; here it is `match` on text.
- **A map shared between threads** is in Java, C# and Go.
- **The calls expected on any of them,** and whether `std.map` has them today:

  | Expected | Where from | `std.map` today |
  | --- | --- | --- |
  | get, put, take out, contains, how many, clear | all | yes |
  | walk the keys, the values, both | all | yes, by walkers |
  | change a value in place | Rust `get_mut`, Zig `getPtr`, C++ `operator[]` | `HashMap` yes, `StrMap` no |
  | find it or put it, in one search | Rust `entry`, Zig `getOrPut`, C++ `try_emplace`, Python `setdefault`, Java `computeIfAbsent` | no |
  | make room ahead | Rust, Zig, C++ `reserve`, C# `EnsureCapacity` | no (a first size only) |
  | keep only those that pass a test | Rust `retain`, C++20 `erase_if`, Go `maps.DeleteFunc`, Java `removeIf` | no |
  | a copy; all of another put in; two compared | Rust, Go `maps.Clone`, `maps.Copy`, `maps.Equal`, and most | no |
  | made from a list of pairs | most | no |
  | sets joined, met, taken away, one within another | all that have sets | yes |

### What was measured and tried

**Five shapes for `u64` keys and `i64` values,** written by hand in Strata and timed on
2026-12-20, each giving the same sums as the others. Nanoseconds an operation: keys put in, found
in another order, looked for when absent, walked (for each key), taken out (half of them), put
back. `std` is today's `HashMap`.

| A thousand keys | Put | Found | Absent | Walk | Out | Back | Bytes a key |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `std` | 39.5 | 17.2 | 19.3 | 4.9 | 28.1 | 15.2 | 65 |
| Slots, the overheads out | 22.9 | 11.2 | 11.5 | 5.0 | 18.2 | 10.0 | 49 |
| Groups of eight under control bytes | 22.6 | 10.0 | 6.4 | 1.15 | | | 34 |
| **Entries in a row, buckets beside** | 22.0 | 11.5 | 10.3 | 0.40 | 18.5 | 9.7 | 32 |
| Entries in a row, groups beside | 19.9 | 10.1 | 6.3 | 0.42 | | | 26 |

| A million keys | Put | Found | Absent | Walk | Out | Back | Bytes a key |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `std` | 104 to 119 | 60 to 68 | 71 to 88 | 11 to 12 | 108 to 139 | 59 to 69 | 67 |
| Slots, the overheads out | 73 to 74 | 44 | 43 to 45 | 8.2 to 8.4 | 61 to 64 | 37 | 50 |
| Groups of eight under control bytes | 46 | 67 to 69 | 11 to 13 | 2.8 | | | 35 |
| **Entries in a row, buckets beside** | 53 | 58 to 59 | 31 to 32 | 0.9 | 90 to 97 | 35 | 33 |
| Entries in a row, groups beside | 73 to 91 | 68 to 84 | 25 to 30 | 0.9 to 1.1 | | | 27 |

- At eight keys, put, found, absent: slots 8.9, 10.8, 9.0; entries and buckets 9.6, 11.5, 8.3;
  groups 15.3, 14.9, 11.4; `std` 17.5, 18.9, 13.0. At a hundred: 12.6, 7.3, 4.3; 13.5, 7.8, 4.6;
  21.0, 10.9, 7.1; 18.8, 14.2, 8.9. At 30,000: 59.7, 14.4, 17.4; 48.0, 16.9, 14.6; 47.8, 18.0,
  6.6; 74.0, 23.9, 25.1.
- Run twice more while the machine was doing other work, a million keys found: slots 45 to 65,
  entries and buckets 67 to 102, `std` 62 to 73. The ratio of entries to slots was 1.3 on the
  quiet run and 1.4 to 1.8 on the busy ones.
- Why groups tell an absent key fastest: their control bytes are one byte a slot, 2 MB for a
  million keys, and stay in the caches when nothing else does. Buckets of eight bytes, 16 MB, do
  not. It is not the length of the search: the buckets were half full or under at every size
  timed.
- Taking a key out of entries and buckets is slower than out of slots in a large table (90 to 97
  against 61 to 64) for it reads the last entry's bucket as well.
- Taking out was not written for the two shapes with groups.

**The keys in one row and the values in another,** timed beside the entries as records on a busy
machine: found at a million 83 to 112 against 78 to 102; at a thousand 25 against 12, which is
taken to be the two rows lying at the same place in two pages (not shown).

**Text keys of 20 bytes,** the same six measures. "Owning" copies each key into blocks of 64 KiB.

| A thousand keys | Put | Found | Absent | Walk | Out | Back | Bytes a key |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `std` `StrMap`, which owns its keys | 107 | 26.7 | 26.4 | 5.9 | 63.5 | 52.5 | 97 |
| `std` `HashMap[str, i64]` | 39.8 | 32.4 | 26.3 | 5.4 | 41.3 | 23.7 | 81 |
| Slots with the hash kept | 35.1 | 24.2 | 23.4 | 6.3 | 28.9 | 20.4 | 81 |
| Groups of eight, the hashes in a row | 35.9 | 23.5 | 15.2 | 1.3 | | | 67 |
| **Entries in a row, buckets beside** | 32.4 | 25.5 | 22.0 | 0.53 | 43.5 | 21.3 | 40 |
| **The same, owning its keys** | 37.9 | 25.8 | 21.6 | 0.53 | 43.8 | 26.5 | (one block) |

| A million keys | Put | Found | Absent | Walk | Out | Back | Bytes a key |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `std` `StrMap`, which owns its keys | 313 to 323 | 221 to 224 | 114 | 10.9 | 224 | 174 to 197 | 99 |
| `std` `HashMap[str, i64]` | 145 to 158 | 194 to 200 | 107 to 115 | 11.5 to 12.7 | 125 to 131 | 102 to 111 | 83 |
| Slots with the hash kept | 133 to 138 | 135 to 141 | 84 to 85 | 9.3 to 9.6 | 119 to 123 | 73 to 74 | 83 |
| Groups of eight, the hashes in a row | 90 to 92 | 170 to 174 | 27 to 28 | 2.8 | | | 69 |
| **Entries in a row, buckets beside** | 84 to 96 | 195 to 206 | 77 to 86 | 1.2 to 1.3 | 145 to 153 | 85 to 86 | 41 |
| **The same, owning its keys** | 97 to 103 | 262 to 266 | 77 | 1.2 to 1.3 | 144 to 148 | 98 | 61 |

- The four that hold their keys as views are flattered where a key is found: the key looked for
  and the key held are the same bytes, already read. The two that own their keys are the honest
  figures there. Against today's `StrMap` the owning map puts a key in 2.8 to 3.2 times faster,
  tells an absent key a fifth to a third sooner, takes two thirds of the room at a million, and
  finds a key level at a thousand, 15 in 100 slower at 30,000 (57.5 against 50.1) and 18 in 100 slower at a million: it
  reads a bucket, an entry and the key's bytes where `StrMap` reads a slot and the bytes.
- The block of 64 KiB for a map of a thousand keys is why the design's blocks start small.

**Keys taken out and put in, turn after turn,** to see whether a table slows. A tenth of the
keys taken out, oldest first, and as many new ones put in, 200 turns at a thousand keys and 30
at a million; found and absent timed before and after. The three give the same sums throughout.

| | Found, before; after | Absent, before; after | Out and in, a pair | Rebuilt |
| --- | --- | --- | --- | --- |
| Slots, a thousand | 12.0 to 12.4; 12.2 to 12.5 | 13.9 to 14.2; 15.2 to 15.5 | 41 | never |
| Groups, a thousand | 10.4 to 10.6; 10.3 to 10.8 | 7.3 to 7.4; 6.9 | 29 to 35 | 8 times |
| Entries in a row, a thousand | 12.3 to 12.5; 12.4 | 12.7; 13.6 to 13.7 | 47 | never |
| Slots, a million | 48 to 55; 47 to 66 | 48 to 77; 49 to 58 | 141 to 151 | never |
| Groups, a million | 84 to 90; 79 | 12 to 15; 20 to 21 | 123 | 17 times |
| Entries in a row, a million | 66 to 77; 76 to 84 | 35 to 37; 36 to 43 | 153 to 157 | never |

- Slots and entries in a row take a key out by moving later ones back, leave nothing behind, and
  are no slower after.
- Groups leave a marker where the group has no empty slot, since a search that went past the
  group must still go past it. An absent key then takes half as long again at a million, and the
  table is rebuilt when markers and keys together fill it, about once for every two turns here.
  It is still the soonest to tell an absent key, and its pair of out and in the cheapest. In the
  small table the first rebuild doubled it (69 bytes a key against 34), which a better rule for
  when to rebuild at the same size would mend.

**Values of 64 bytes,** `u64` keys, to see which shape minds a large value:

| | Put | Found | Absent | Walk | Bytes a key |
| --- | --- | --- | --- | --- | --- |
| `std`, a thousand; a million | 53; 203 to 240 | 20; 79 to 89 | 22; 83 to 85 | 12; 19 to 21 | 180; 184 |
| Slots | 37; 161 to 171 | 12.8; 54 to 67 | 14.5; 60 to 65 | 9.4; 14 to 16 | 163; 167 |
| Entries in a row | 32; 92 to 94 | 14.1; 80 to 84 | 12.4; 35 to 37 | 0.7; 4.2 to 4.5 | 90; 92 |

It is slots that mind: every empty slot is as large as a full one, so they take nearly twice the
room and move twice as much when they grow. Moving the row of entries, which was the worry, is
the cheap one.

**What a keyed hash costs,** `std`'s `hash.siphash24` as it stands, timed on 2026-12-20. One
hash, each feeding the next: a `u64` by one multiply 1.1 ns, by `reflect.hash` 5.0, by SipHash-2-4
over its 8 bytes 43; 20 bytes of text by `reflect.hash` 10.3, by SipHash-2-4 56 to 58. Maps of
text keys built on it, put, found, absent: a thousand keys, slots 85, 73, 73 and entries in a row
84 to 89, 73, 70, against 33 to 36, 25 to 26, 22 to 24 with today's hash; a million, entries in a
row 152, 249, 141. `siphash24` is not at its best for short keys: SipHash-1-3 written out by hand in
Strata, a `u64` as two blocks and the bytes eight at a time through a row, takes 8.0 to 8.3 ns
for a `u64` and 11.6 to 12.1 for 20 bytes, a fifth of `siphash24`'s time. Maps on it, put, found,
absent: `u64` keys, eight keys 15.7, 23.3, 15.6 against 9.8, 12.1, 8.9 by one multiply; a
thousand 28, 23, 19 against 21 to 23, 12, 11; a million 69, 103, 52 against 52, 57, 31. Text keys,
a thousand: 37 to 44, 30, 24, and owning its keys 42 to 43, 30, 24; a million 93, 211, 101, and
owning 154, 316, 103.

**Floats as keys,** tried on today's `HashMap[f64, i64]`: a value put under `0.0` is found under
`-0.0`, the two being equal; a NaN put twice makes two keys, and `get` of it gives nothing.

**Five things the design leans on,** tried on the compiler of 2026-12-20:

- `loop e in m.entries()` over today's `HashMap`, whose `entries()` is a walker with `next`, and
  over a slice of the same records: the same line for both.
- `==` on two `HashMap`s, and on two `Vec`s, is refused today: "Allocator is an interface". So
  no program compares two maps by their addresses by mistake.

- A function returning `[]Entry[K, V]` over a generic map's memory is walked with `loop`, and a
  value is changed through it.
- A field of type `void` takes no room: `Entry[u64, void]` is 8 bytes, and a map to `void` was put
  to and walked as a `[]u64`. An empty record, `{}`, takes one byte and is not what a set wants.
- `std.cpu` has `prefetch`. It was not used: an entry's place is not known until its bucket is
  read.

**Not checked:** the real `HashMap` through `std.reflect`; maps under nine keys with no buckets;
groups with text keys taken out; a seeded map of any shape; anything on another machine. Every figure is one or two runs,
and the machine was in use for some.

## How it was reached

Kept short, for whoever wonders why it is as it is:

- TEXT.md's survey, earlier the same day, found that two shapes of table fit two kinds of work.
  The survey for this document turned up a third, entries in a row, and the document was first
  written as though that one replaced the other two, before it had been talked through. The
  user's answer was all three, and that the measure of what `std` should have is what a user
  expects to find, since what Strata will be used for is not known.
- STD_NET_FILES.md's decision on seeding predated this work and gave way to decision 8.
- Astra read TEXT.md and this document on 2026-12-20 and found faults in both. Each was tried
  or read before it was taken up. For maps these held and are mended in the design:

  - The slice from `entries()` lets a key or the order be changed and the buckets left wrong:
    "What a program sees", with a check that costs nothing.
  - A key that is a view must stay unchanged as well as alive: "Keys", with a check in `--debug`
    builds. The wider question the review raised, what may be done through a view, was answered
    for the language in TEXT.md, decision 18: nothing is added, and this check is its part here.
  - The comments disagreed on when a view ends ("grows" in one place, "a key is added" in
    another): "Views, and what ends them", one table.
  - `StrMap.try_reserve` with one count could not keep its promise: two counts.
  - "The order put" was untrue after a `remove`: said exactly, with A, D, C.
  - A NaN as a key, a key longer than a block, a costly value given to `get_or_insert`, and what
    makes two keys one in a `BTreeMap`: each now says what happens.

## Sources

- Read in full for this: Martin Ankerl, "Which C++ Hashmap Should You Actually Use?"
  (<https://martin.ankerl.com/2026/09/04/which-hash-map/>: of eight C++ maps over fifteen kinds
  of work the one with entries in a row leads overall, by its walking; a flat map of groups is
  quickest on eight of the fifteen; a flat map briefly holds twice its memory as it grows).
- Read in part, the page being long: the same author's "Four Buckets at a Time"
  (<https://martin.ankerl.com/2026/09/04/unordered-dense-four-buckets-at-a-time/>: the shape of
  his map, eight-byte buckets of a fingerprint and a place beside a vector of pairs; one branch a
  bucket is mispredicted more than once a search, and comparing four buckets at once with SSE2
  made finding 1.6 times faster).
- Read in full for TEXT.md and used again: hashbrown's page, Go's account of its map, Zig's
  `hash_map.zig` (TEXT.md, "Sources").
- Read as summaries of searches, not in full: Microsoft's reference for `OrderedDictionary<TKey,
  TValue>` (<https://learn.microsoft.com/en-us/dotnet/api/system.collections.generic.ordereddictionary-2.enumerator?view=net-9.0>:
  in .NET 9, with `IndexOf`, `GetAt` and `Insert`); Odin's list of containers
  (<https://pkg.odin-lang.org/core/>: `avl`, `rbtree`, `lru`, `handle_map`, `priority_queue` and
  others; no set among those seen); Zig's `array_hash_map.zig` (the order put is kept;
  `swapRemove` costs the same at any size and `orderedRemove` the length; `HashMap` is advised
  where walking is not the work); Rust's `RandomState` (SipHash-1-3 under a random key for each
  map); Go's issue 66841 (its maps seeded, with no promise against flooding); Go's map order
  made unpredictable so that no program leans on it.
- Read as summaries of searches, for TEXT.md's first survey of maps and carried here: ClickHouse
  on its hash tables (<https://clickhouse.com/blog/hash-tables-in-clickhouse-and-zero-cost-abstractions.md>:
  linear probing with key and value in one cell, ahead of a grouped table at grouping) and
  DuckDB on its table for aggregation (<https://duckdb.org/2022/03/07/aggregate-hashtable>). And
  that games keep hash maps out of what runs every frame and go by index, as `kit/ds/slotmap`
  does.
- From memory and not read for this: Python's compact `dict` and its order since 3.7; C#'s
  `Dictionary` as buckets over an array of entries; Rust's `indexmap`; and the table of what each language's
  standard library has, but for the entries marked read.
