# `kit.compress`: making data smaller, and opening what others packed

Reference for Strata `v1.11.0`: what the kit holds and what it expects of its caller. For signatures, settings and edge cases, read the modules in [this folder](.), or run `strata doc` on one (`strata doc kit/compress/zstd.str`). Each opens with what it is for and how it is called.

Twenty-one formats for bytes, ten kinds of archives, packers that know the shape of records, numbers and texts, patches between versions, and every part that these are made of for whoever builds a format of their own. All of it is written in Strata and needs no library and no other kit. Some modules come with a notice that a program which uses them has to bring along: [LICENCES.txt](LICENCES.txt).

```strata
use kit.compress.archive
use kit.compress.base.files
use kit.compress.format
use kit.compress.zstd
use std.mem

up fn once(data: []u8) -> void ! format.Err {
    let alloc = &mem.heap
    var small = zstd.compress(data, zstd.Settings { }, alloc)           // a Vec[u8]
    defer small.free()
    var back = try zstd.decompress(small.slice(), 64 << 20, alloc)      // at most 64 MB, or TooLarge
    defer back.free()
    let done = try archive.extract("mod.zip", "mods/new", files.How { }, alloc)
    return ok()
}
```

A newcomer meets four modules: `zstd` for one's own data, `gzip` for other people's, `zip` for files, `archive` to unpack what comes.

## What it promises

1. **What comes from outside is hostile.** No input makes a program crash, read or write where it may not, hang, or take more memory than it was told it may. Whoever unpacks says how much at most: it is a parameter, not a setting.
2. **Right or refused.** Every check that a format has is made. What is not read is refused by name (`Unsupported`), never given back wrong. A format without a checksum cannot tell every damage; its module says so.
3. **Others can read it.** What is written follows the format, and is read by other programs where there was one to ask: [what was asked](#working-on-the-kit).
4. **The same bytes every time.** The same data and settings give the same output, on any machine and with any number of threads, within a version of the kit. An archive has no times in it but those it is given.
5. **One shape.** Whoever knows one format knows them all: the same calls, the same `format.Err`, the same names of efforts.
6. **What is not used is not in the program**, and that is measured for every module.
7. **No other kit is imported.** What needs threads or a cipher takes an interface; `kit.jobs` and `kit.crypto` have them.

## Which one to use

| To | Use |
|---|---|
| Save a project, a cache, a level | `zstd` |
| The same where even that takes too long to read | `lz4` |
| Save many records: a mesh, a log, a table | `rows` |
| Keep long rows of numbers, or millions of short texts, and read any one of them | `numbers`, `texts` |
| Pack small things that are much alike | `zstd.dictionary` |
| Read any place of something big without unpacking the rest | `zstd.parts` |
| Ship the next version of a program | `patch.bsdiff` |
| Ship the next version of anything else | `zstd.after` |
| Make text or JSON as small as it gets, slow to pack and to read | `ppmd` |
| Make a program as small as it gets | `xz` |
| Speak HTTP | `gzip`, `brotli`, `zstd`; `any.Web` finds one by its name there |
| Make an archive that others can open | `zip`; `tar` in `gzip` for Unix |
| Keep a program's assets in one file | `zip` with `File.align`, mapped; `view` gives an entry where it lies |
| Open what someone sends, whatever it is | `archive`, `any` |
| Hand textures to the graphics card packed | `gdeflate` |
| Store equal parts of many files once, or send only what the other side lacks | `chunks` |
| Know that bytes are as they were | `crc`; against somebody who means harm a sum of `kit.crypto` |
| Write a format of one's own | `base.own`, and the rest of `base` |

Where more than one would do:

| Use | And not |
|---|---|
| `zstd` between one's own programs | `gzip`, `lzfse`, `brotli`, `bzip2`: larger, slower, or both |
| `lz4` | `snappy`, `lzo`, `lzf`, `xpress`, `lzss`, `lzw`: they are here for the files and wires that have them |
| `patch.bsdiff` | `patch.vcdiff`, unless `xdelta3` is at the other end |
| `rows` for records | `zstd` over their memory: 1.6 to 5 times as large in the three below |
| `zstd.Small` for what is shipped | `Smallest`, unless minutes do not matter |

## One shape for every format

```strata
let small = zstd.compress(data, zstd.Settings { }, alloc)            // a Vec[u8]
let back = try zstd.decompress(small.slice(), 64 << 20, alloc)       // at most 64 MB, or TooLarge
let n = try zstd.decompress_into(small.slice(), room, alloc)         // into a place of one's own
let told = zstd.size(small.slice())                                  // ?i64: what it says it unpacks to, if it says

var r = try zstd.Reader.new(&file, zstd.Reading { }, alloc)          // a part at a time; an io.Reader itself
defer r.free()
var w = zstd.Writer.new(&out, zstd.Settings { }, alloc)              // an io.Writer itself
defer w.free()
w.write_some(bytes)
w.flush()                                                            // all so far can be read at the other end
try w.finish()
```

- `compress` does not fail. `decompress` takes memory as output comes, not as a header promises it.
- `Writer.finish` has to be called, and says whether everything arrived. Without it there is a file that a reader refuses as `Truncated`: never one that looks whole.
- `io.IoErr` can only say `Failed`; `r.why()` has the `format.Err` after that.
- A few formats have less, where they are a bare block or need all of the data; each module says so.

**An effort** is how hard to try: `Fast` while someone waits, `Usual`, `Small` for what is written once and read often, `Smallest` where minutes are fine; `Stored` in `deflate`, `zlib` and `gzip` only wraps. Not every format has all of them. An effort is a record, not a number, so it can be tuned, and a program holds only the way to search that it names:

```strata
var e = zstd.Small                                                   // the same, but it tries longer
e.find.tries = 64
let less = zstd.compress(data, zstd.Settings { effort: e }, alloc)
```

**Many threads.** `many` in a format's settings takes any `format.Many`, and `std.jobs.Pool` is one. The bytes are the same with it and without, and the allocator may be one for a single thread, such as an `Arena`: the threads take turns at it.

```strata
let pool = jobs.Pool.new(alloc, jobs.default_workers())
let small = parts.compress(data, 1 << 20, zstd.Settings { }, pool, alloc)
let other = gzip.compress(data, gzip.Settings { block: 1 << 20, many: pool }, alloc)
```

It works where data is in parts: writing `zstd.parts`, `lz4`, `gzip` and `xz` with a `block`, `bzip2`, `rows`, `base.own`, and a zip's entries by `Writer.add_all`; reading `Parts.all`, `xz.decompress_by`, and `extract` of archives that have each file by itself.

## Records

```strata
type Corner = { at: [3]f32, normal: [3]f32, uv: [2]f32, bone: u16 = 0 }

let small = rows.compress(corners, rows.Settings { }, alloc)
let back = try rows.decompress[Corner](small.slice(), 1 << 20, alloc)    // at most a million of them
```

A type's fields are known when compiling, so each goes by itself, in the way that makes it smallest. The names and kinds of the fields are written once at the front, and what is saved outlives a change of the type: a field that is gone is passed over, and a new one is taken from the item given to `decompress_like`. Pointers, slices and texts are refused when compiling, by the field's name.

| Bytes | In memory | `zstd` | `rows` |
|---|---|---|---|
| Corners of a mesh | 2,880,000 | 1,583,000 | 722,000 |
| A log: time, number, state | 2,400,000 | 716,000 | 143,000 |
| Things in a game | 1,680,000 | 798,000 | 492,000 |

## Archives

```strata
var a = try archive.open_file("mod.tar.gz", files.Reading { }, alloc)
defer a.free()
loop e in a.entries() { fmt.println("{} {}", e.name, e.size) }
let e = a.find("mod.toml")
if e != null { let text = try a.read(e, alloc) }
```

Every kind has the same `open`, `entries`, `find`, `read`, `write_to` and `extract` by itself too, and `archive` finds out which it is. How much may come out is told at the door, in `files.Reading`: 4 GB and a million entries unless told otherwise.

Refused before anything is written, as `format.Err.Unsafe`; `files.unsafe_one` says which entry it is:

- a name that leaves the folder: `..`, a drive, a leading `/`, a stream (`a.txt:b`);
- what Windows takes for something else: `CON`, `nul.txt`, a dot or space at the end, `< > " | ? *`, control characters;
- two names that are one on Windows, and a file where a folder of that name is needed;
- in a `zip`, entries that lie over one another, and a name or size that is one thing at the entry and another in the list.

A link becomes a copy of what it points at, if that is in the archive; otherwise it is refused. `files.How` says what becomes of links and of files that are there already.

**A password**: `lock: format.Lock { password, with: &tools }`, in `files.Reading` and `files.How` to read, in `zip.Writer` and `seven.Writer` to write, where `tools` is a `kit.crypto.locks.Tools`. A program with that asks for a processor with AES, and says so where there is none. The old cipher of `zip`, which is broken in minutes, is read and never written.

## Modules

| For a program's own data | |
|---|---|
| `zstd` | Zstandard (RFC 8878): the one to take when nothing speaks against it |
| `zstd.dictionary` | For many small things that are alike: 2,000 records of 120 bytes take 224 KB without and 89 KB with one |
| `zstd.parts` | Any place of something big, without the rest; the reference's *seekable format*, which any program reads |
| `zstd.after` | What is new since something that the reader has as well; `zstd --patch-from` |
| `lz4` | The fastest to read; frames, and bare blocks |
| `ppmd` | The smallest for text and for data written as text. Reading takes as long as writing |
| `rows` | Records of one type, field by field |
| `numbers` | Rows of integers or floats, any one of which can be read; Stream VByte |
| `texts` | Many short texts, any one of which can be read, compared and looked up as it is packed (FSST) |

| For other people's | |
|---|---|
| `deflate`, `zlib`, `gzip` | What PNG, HTTP, git and `zip` are made of (RFC 1951, 1950, 1952); deflate64 is read |
| `brotli` | HTTP, and fonts for the web (RFC 7932). It brings 122 KB of words |
| `xz`, `lzma`, `lzip` | One coder in three wrappings, with filters for programs in `.xz` |
| `bzip2` | `.bz2` |
| `snappy`, `lzo`, `lzf` | Databases; Linux and old games; Redis and clouds of points |
| `lzfse` | Apple's, with its small sister LZVN |
| `xpress`, `lzx`, `lzms` | Windows' own; the last two are read only |
| `gdeflate` | For graphics cards, by DirectStorage |
| `lzw` | GIF, TIFF, PDF, `.Z`, each with its own order of bits |
| `lzss` | A flag, then a byte or a repeat, in any layout: `Slz1`, `Yaz0`, `Lz10`, `Lz11`, `Heatshrink`, `Okumura`, or one's own |
| `any` | Whatever it is, by its first bytes |

| Archives | |
|---|---|
| `archive` | Any of these |
| `zip` | Read in place and written to any `Writer`; ZIP64, passwords, deflate and, by `zip.Every`, all other methods in use |
| `tar` | Old, `ustar`, GNU's and `pax`; from and to a stream |
| `seven` | 7z, with its filters, many files packed as one, passwords |
| `cab`, `cpio`, `ar` | Windows' cabinets; Linux packages and start images; `.a`, `.lib`, `.deb` |
| `iso`, `wim`, `rpm`, `lha` | Read only: discs, with Joliet, Rock Ridge and UDF; images of Windows; Linux packages; LHA, with ARJ |

| Versions of the same thing | |
|---|---|
| `patch.bsdiff` | The smallest for programs |
| `patch.vcdiff` | RFC 3284, as `xdelta3` writes and reads it |
| `chunks` | Data cut where its content says (FastCDC): a byte put in at the front changes one piece, not all |

| Below them | |
|---|---|
| `format` | `Err`, `Many`, `Crypto`, `Lock`, and what a `Reader` and a `Writer` are |
| `crc` | Any CRC of 8 to 64 bits, and fourteen that have names |
| `base.own` | A format of one's own: two functions are written, the frame, checksum, limits, streams and threads are there |
| `base.prove` | Whether a packer is right, and what it takes: any packer |
| `base.find`, `base.copy` | Finding repeats, in several ways of one shape; copying them |
| `base.huffman`, `base.fse`, `base.rans`, `base.range` | Four coders, with the odds of the caller's |
| `base.sort` | All ends of a text in order; Burrows and Wheeler's, both ways |
| `base.bits`, `base.stream`, `base.side` | Bits from either end; a window that moves; work shared out and put in order |
| `base.front`, `base.runs`, `base.apart`, `base.filter`, `base.bcj2` | What is done to bytes before they are packed |
| `base.lzma.read`, `base.lzma.write`, `base.ppmd.*`, `base.words` | The bare LZMA; PPMd's model and its coders; Brotli's words |
| `base.files`, `base.lock` | What archives share: entries, limits, what is safe to write; passwords |

## What it costs

Measured by [`examples/compress_lab.str`](../../examples/compress_lab.str) on one machine (i5-9600K), one thread, over 10 MB of source text. Speeds are in millions of bytes a second, of the text as it is unpacked, with the memory for it taken anew each time.

| | % of it | Packs | Reads | | % of it | Packs | Reads |
|---|---|---|---|---|---|---|---|
| `lz4` `Fast` | 46.3 | 331 | 1,211 | `gzip` `Fast` | 33.7 | 151 | 493 |
| `lz4` `Usual` | 43.5 | 287 | 1,147 | `gzip` `Usual` | 28.4 | 35 | 583 |
| `lz4` `Small` | 34.8 | 41 | 1,178 | `gzip` `Smallest` | 26.9 | 3 | 569 |
| `zstd` `Fast` | 32.3 | 195 | 596 | `brotli` `Usual` | 25.3 | 37 | 446 |
| `zstd` `Usual` | 28.8 | 165 | 653 | `brotli` `Smallest` | 21.6 | 1 | 378 |
| `zstd` `Small` | 25.2 | 34 | 725 | `bzip2` | 22.1 | 18 | 55 |
| `zstd` `Smallest` | 22.1 | 2 | 690 | `xz` `Usual` | 21.5 | 2 | 104 |
| `snappy` | 45.2 | 240 | 553 | `lzma` `Fast` | 25.7 | 32 | 93 |
| `lzfse` | 27.3 | 43 | 738 | `ppmd` | 20.2 | 13 | 12 |

With many threads, in milliseconds for the same 10 MB; the zip and the folder are 2,000 files of 5 KB:

| Threads | 1 | 2 | 4 | 6 | | Threads | 1 | 2 | 4 | 6 |
|---|---|---|---|---|---|---|---|---|---|---|
| `zstd.parts`, packed | 70 | 39 | 24 | 20 | `gzip` in blocks | 307 | 161 | 96 | 70 |
| `zstd.parts`, read | 18 | 10 | 6 | 5 | `bzip2` | 567 | 317 | 184 | 143 |
| `lz4` | 36 | 22 | 15 | 12 | `xz` in blocks, packed | 3,315 | 1,856 | 1,209 | 773 |
| `zip`, `add_all` | 227 | 116 | 64 | 46 | `xz` in blocks, read | 99 | 53 | 30 | 21 |
| `extract` to a folder | 1,043 | 823 | 779 | 792 | | | | | |

Making files is Windows' work, so a folder gains little.

Patches for a compiler of 9.5 MB, from one build to the next: `patch.bsdiff` 1.23 MB, `zstd.after` 2.0 to 2.6 by effort, `patch.vcdiff` 3.9. For its 3.6 MB of sources, from one version to the next: `zstd.after` 2.3 to 3.2 KB, `patch.bsdiff` 3.1, `patch.vcdiff` 4.2.

The other kinds of data are in [`examples/compress_bench.str`](../../examples/compress_bench.str), and your own in [`examples/compress_lab.str`](../../examples/compress_lab.str): drop a file on it.

**A program holds what it calls.** Reading `lz4` adds 7 KB, `gzip` 22, `zstd` 21; writing them 14, 39 and 33. Brotli reads with 153 KB, 120 of which are its words. `archive`, which brings everything, is 534 KB. That a format can work with many threads costs 1 to 4 KB, used or not. [`tests/measure/kit_compress.str`](../../tests/measure/kit_compress.str) has every module with its limit. What brings everything says so: `any.Every`, `archive`, `zip.Every`, `seven.Every`, `effort_of`.

## What is not here

| | Why, and where instead |
|---|---|
| RAR | Its licence forbids a packer, even for tests, and a reader that no real file has tried is not shipped. With some files at hand it can be written, for versions 2.9 to 5, from what libarchive has under BSD. `any.kind` knows it by name |
| Writing LZX, LZMS, ISO, WIM, LHA | `xpress`, `cab` and `tar` write what the same programs read |
| Oodle; PKWARE's strong encryption | sold and not published; asks for a licence |
| ACE, StuffIt, ARC, ZOO | not published, or no files and no program to check against |
| ZPAQ, cmix | an archive carries a program that has to be run to read it; minutes for a megabyte |
| OpenZL's format | still changing; `rows` does what it is for |
| Images of disks and file systems (NTFS, VHD, SquashFS) | they are file systems, not packers |
| A format for assets | a `zip` with `align` and Zstandard is one, and everybody has a program to look into it |
| Sound, pictures, meshes | `kit.audio.codec`, `kit.media.codec`, `kit.model` |
| Changing an archive in place | `zip.Writer.copy` into a new one, which cannot be left half done |

**Refused**, though others have it:

- **Numbers for efforts.** 6 is usual in one format and slow in another, and nobody remembers which. `zstd.effort_of` takes the reference's number, for a list that a user picks from.
- **`decompress` without a limit.** Where it is a setting, or something to be done around the call, it is forgotten.
- **An error type for each format.** There is one, and it has a sentence for the user.

## Working on the kit

Tests stand at the end of each module, and in [`kit/tests`](../tests) as `kit_compress_*.str`. `base.prove` makes most of them: there and back over six kinds of data and made-up ones, every byte wrong, every length cut, every split of a stream, no more memory than told. Run them with `strata rails --memory` after a change in `base.copy`, `base.stream` or anything that writes past an end on purpose, and `kit_compress_threads.str` with `--threads`. One of `ppmd`'s, "whatever the bytes are, I stays within its memory", takes longer than rails allows and has to be cut in pieces for it.

A setting that decides which large function runs carries the function, and what reads and what writes never stand in one record or table. The compiler keeps what is named, so a `match` over efforts would bring all of them.

Held against other programs, both ways, by the scripts `compress_files.py`, `archive_files.py`, `windows_images.py`, `old_archives.py`, `gdeflate.py` and `patches.py` in [`tests/measure`](../../tests/measure): 7-Zip, `bsdtar`, GNU `tar`, zlib, bzip2, liblzma, libzstd, libbrotli, liblz4, LZO's own library, Python, .NET, and Windows' `cabinet.dll`, `ntdll.dll`, `makecab` and `expand`. **Not held against a program of others**, since there was none here: `snappy`, `lzf`, `texts`, `gdeflate`, `patch.bsdiff`, `patch.vcdiff`, `lha`'s oldest method, and reading what Apple packed as `lzfse` (7-Zip reads what is written here). Those follow their descriptions, and GDeflate, the patches and LHA were written a second time in Python to compare; the first file from outside is worth a look.
