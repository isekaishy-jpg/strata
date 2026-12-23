# `kit.texture`: procedural textures

Reference for Strata `v1.10.0`: what the kit holds and what it expects of its caller. For signatures and edge cases, read the modules in [this folder](.), or run `strata doc` on one (`strata doc kit/texture/bake.str`).

`kit.texture` creates tileable surface data without a graphics device. The CPU tools depend on `kit.procgen`, `kit.math`, `kit.jobs` and `kit.openpbr`. Run `strata test kit/tests/texture_bake.str --both --no-cache` from the Strata checkout.

```strata
use std.mem
use kit.texture.recipe
use kit.texture.bake

fn panel(a:mem.Allocator) -> ?bake.Maps {
    let p=recipe.Recipe { kind:recipe.PAINT,seed:460,wear:0.45,light:1.0 }
    return bake.cached(&p,512,512,"build/texture-cache",a,null)
}
```

## Authoring

The built-in finishes are PAINT (painted aluminium), ANODIZED, STEEL, CARBON, RUBBER, ASPHALT, CONCRETE, BASALT, SAND, DIRT, CERAMIC and PLASTIC. The seed controls field variation. Repeat is an integer tile count. Tint is linear RGB. Relief scales slopes in UV units. Light controls the emissive strip on metal finishes.

Use `bake.run` with a pure function of type `bake.Program` to supply a custom pattern. It receives the recipe and normalized pixel-center coordinates. Return a linear `recipe.Sample`. Start with `recipe.evaluate` to modify an existing finish. Combine `field`, `ramp`, `line` and `disc` to construct periodic masks. Share masks across channels. Height and fine detail are differentiated separately with wrapped neighbors and composed with reoriented normal mapping. For analytical gradients call `recipe.slope` or `recipe.normal` directly.

## Storage

`Maps.data` contains four planar RGBA8 mip chains. Each starts at `i * plane` and runs largest to smallest, halving dimensions with a floor of one. `Maps.channel(i)` returns the complete chain. The caller owns the allocation. Use an arena or free the data once. Linear-space area filtering includes the final row and column on odd dimensions. Normal variance contributes to mip roughness.

| Plane | RGB | Alpha |
| --- | --- | --- |
| 0 | sRGB base | Height |
| 1 | Linear tangent-space normal, +Y | Anisotropy |
| 2 | Linear visibility, roughness, metallic | Coat coverage |
| 3 | sRGB emission | Reserved |

`bake.sheet` packs a regular atlas or single-row trim sheet with replicated gutters. Use `bake.region` to obtain the normalized interior rectangle. Allow sufficient padding for the expected minification. Use independent array slices where sampling across tiles at very coarse mips is unacceptable.

`bake.encode` and `bake.decode` serialize the standard recipe in a fixed 76-byte little-endian record. The cache key includes its schema, all parameters and the requested dimensions. Bump the schema when the generator changes. A checksum and length protect cache reads. Failed writes are nonfatal. Custom programs own their cache keys.

## Concurrency and editing

Pass a jobs pool to `generate` or `cached` for parallel rows. `stream.start` admits a background bake subject to a caller-provided byte estimate. Keep the pool alive, poll `ready`, borrow the result via `wait`, then call `release` exactly once after copying it. Workers never access graphics handles. `bc3.encode` is an optional block encoder for colour and scalar alpha.

`paint.create` owns the texel and vertex state of one mesh identity. Begin one history entry per stroke, then call `stamp` for texture paint or `dab` with a distance and neighbor indices for vertex paint. For smoothing, take a snapshot before traversing vertices. The three planes hold material weights, linear tint and coverage, and surface responses. Zero weights reveal the procedural mix. Modes 0 through 4 are replace, add, erase, smooth and flood. Undo and redo swap snapshots in a bounded history. Save files include identity, dimensions, vertex count and a payload checksum. Change the identity when mesh indexing changes. Call `destroy` once.

### Streaming and portable texture pages

`kit.texture.pages` adds the STP1 directory alongside existing recipes,
cache files and paint. Pass contiguous RGBA8 mip chains to `cook`, one
per slice, with a generator revision, source key and explicit channel role.
`Spec.bytes()` includes the table. `inspect` accepts a header and complete
table plus the actual file size and byte ceiling. Read a requested page
using the checked offset and length, then call `Page.verify`. `open` also
checks every payload. Keep source buffers immutable while borrowed.
Checksums detect corruption. They do not authenticate the file.

`kit.texture.block.blocks` encodes BC4 masks and BC5 tangent XY in linear space.
BC5 discards Z and A. Select RGBA8 for the normal and anisotropy plane,
and for ORM with coat. BC3 is optional for base and emission. Compressed
payloads use replicated edge padding on nonmultiples of four.

`kit.texture.stream.Queue` accepts a borrowed jobs runtime. The owner
requests a stable ID and revision, then pumps delivery before borrowing
a result. Matching duplicates share one lease. Urgent requests promote
queued work. Cancellation rejects late publication. Polling happens per
row, including mip generation. Scratch and output accounting stay charged
until `release`. Destroy the queue on the owner before destroying the
runtime. Low can be disabled, aliased or served by one shared worker.
Existing pool tickets are unchanged. See `kit/tests/texture_pages.str`.

`bake.cutout_mip` builds one smaller straight-alpha sRGB level. Pass
the same base-level coverage fraction and byte threshold for each level.
RGB is area filtered in premultiplied linear light. Histogram correction
targets coverage measured at texel centres. Filtered silhouettes and
subpixel details can still change. Use only on alpha-tested surfaces.
The normal, painted and packed material chains keep their own semantics.

`pages.tail` reads a range per slice starting at a supplied level and
writes a new self-contained STP1 file. Allocate `tail_spec(first).bytes()`
after checking the optional result. A reader implements
`read(offset:i64,dst:[]u8) -> bool` and must fill the entire slice or fail.
Offsets are relative to the original STP1 file. Keep the inspected table
immutable and do not overlap the output with it. The source key and
compression survive unchanged. Discard all output on a false result.
