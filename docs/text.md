# Fonts, text layout and editing

[Strata](../README.md) · [Language reference](../REFERENCE.md)

Use [kit.text](../kit/text/) to shape, draw and edit UTF-8 text. For window events, input methods and presenting a pixel buffer, see [Windows and controls](desktop.md). Run the commands below from the repository root.

## Fonts and single-line text

Import `kit.text.font` to resolve a Windows system font and shape a UTF-8 line. `font.Spec` selects a family, logical em size, weight, and italic style. `Face.load` takes a GDI device context and the window's DPI scale. The resulting face exposes ascent, descent, height, and external leading in physical pixels. The workbench uses this module for labels and text measurement.

Every owner in the text and UI kits takes its allocator when it is made and keeps it: `font.Face.new(alloc)`, `font.Line.new(alloc)`, `paragraph.Layout.new(alloc)`, `runs.Paragraph.new(alloc)`, `atlas.Atlas.new(alloc)`, `fontbook.Cache.new(alloc)`, `edit.Editor.new(alloc, multiline)`, `textarea.TextArea.new(alloc)`, `ui.Painter.new(alloc)` and the rest, each released with `free()`. The examples here use `&mem.heap`.

```strata
// dc is a live GDI drawing context, for example a kit.pixelbuffer GdiSurface's dc.
var face = font.Face.new(&mem.heap)
defer face.free()
if !face.load(dc, font.Spec { family: "Segoe UI", size: 16.0 }, scale) { return false }
var line = font.Line.new(&mem.heap)
defer line.free()
if !line.shape(dc, &face, "café", font.Direction.LeftToRight) { return false }
let byte = line.hit_test(mouse_x - origin_x)
if byte == null { return false }
let caret = line.caret_x(byte)
return line.draw(origin_x, origin_y, 0xECECEC, clip)
```

The origin is the top left of the line. The clip rectangle is in physical client pixels. `Line` owns its text and shaping data and borrows the face and drawing context. Reuse it for drawing and hit testing while those resources are live. `GdiSurface.resize` preserves the memory drawing context when it replaces the backing bitmap. Reshape the line when the context, font, text, or paragraph direction changes. Invalid UTF-8 and embedded line breaks cause shaping to fail and preserve the previous layout. Caret offsets are UTF-8 byte offsets at native cursor stops. At a bidirectional boundary, `caret_x` returns the leading edge of the following character, or the trailing edge of the final character at end of line. `caret_x` is null for an offset that is not a caret stop, and `hit_test` for a line that has not been shaped.

To ship a font with an app, supply its internal family name and a UTF-8 path. For example, from the repository root this loads the TrueType test fixture.

```strata
var face = font.Face.new(&mem.heap)
defer face.free()
let spec = font.Spec { family: "Strata Fixture TT", size: 18.0 }
if !face.load_file(dc, "kit/tests/fixtures/strata-fixture.ttf", spec, scale) { return false }
```

For bytes from an asset pack, call `face.load_bytes(dc, bytes, spec, scale)` with a `[]u8`. Both loaders verify the selected family and font data before replacing the face. A failed load leaves the previous face usable. For a TTC, use the internal family name of the member you want. The registration is private to the process and owned by the face. You can release the input bytes after loading and destroy the face after its shaped lines and layouts. `face.family_name()` returns the actual selected family as a borrowed UTF-8 string for bundled and system fonts.

Run `strata test kit/tests/font.str` from the repository root for bundled TrueType, OpenType and collection fixtures, font metrics, Unicode caret placement, bidirectional layout, and clipped glyph rendering.

## Grapheme boundaries and input

Cursor movement, deletion, wrapping and trimming respect Unicode 17 extended
grapheme boundaries, keeping combining marks, flags and joined emoji together.
Native shaping can further restrict caret positions. Single-line paste stops
at the first hard line break, including NEL, U+2028 and U+2029.

Run `strata test kit/tests/grapheme.str` for the Unicode conformance cases.
`python tools/gen_graphemes.py` regenerates the tables and tests from
checksum-pinned Unicode data. See `tools/unicode-LICENSE.txt`.

## Font discovery, reuse and fallback

Import `kit.text.fontbook` for installed fonts. Call `catalog.load(dc)` on a `fontbook.Catalog.new(&mem.heap)` to list families, or `catalog.load_styles(dc, family)` to list one family's styles. Iterate `catalog.entries[0..catalog.count]` and read each entry's `name()`, `weight` and `italic`. The catalog merges repeated character sets and skips vertical @ aliases. Use `find(name)` for a case-insensitive lookup or `closest(weight, italic)` on a style list to match slant first and weight second. Names and entry pointers live until the next successful load or `free()`.

Keep one `fontbook.Cache` per drawing context. It reuses system faces by family, scaled em size, weight and italic style. A substituted family returns `null`. The configurable `limit` defaults to 128 faces. Once full, the cache still serves hits and refuses new entries so existing pointers stay valid. Leave cached faces unchanged and destroy the cache after every dependent layout.

```strata
var cache = fontbook.Cache.new(&mem.heap)
defer cache.free()
let base = cache.get(dc, font.Spec { family: "Consolas" }, scale)
let emoji = cache.get(dc, font.Spec { family: "Segoe UI Emoji" }, scale)
if base == null || emoji == null { return false }
let chain: [1]*font.Face = [emoji]
var plan = fontbook.Fallback.new(&mem.heap)
defer plan.free()
if !plan.resolve(dc, base, text, chain[0..1]) { return false }
var layout = paragraph.Layout.new(&mem.heap)
defer layout.free()
if !layout.shape_faces(dc, base, text, width, 2, font.Direction.LeftToRight, plan.spans()) { return false }
return layout.draw(x, y, rgb, clip, 0, 0)
```

The requested face gets first choice for each cluster, followed by the chain in order. You can include faces loaded from files or bytes. If no face covers the cluster, the face with the fewest uncovered scalars wins, with ties going to the earliest face. Inspect `plan.missing[0..plan.missing_count]` for each remaining `codepoint` and its half-open UTF-8 byte range `[start, end)`. A failed resolution leaves the previous plan intact.

For a scrolling editor, let the text area resolve fonts as each logical line enters the layout. Supply host styles in document byte coordinates. An empty style slice uses the base face throughout.

```strata
let none: ?*font.FaceSpan = null
if !area.prepare_fallback(dc, base, clip, 2, font.Direction.LeftToRight, mem.view(none, 0), chain[0..1]) { return false }
return area.draw(0xEEEEEE)
```

The layout copies the ordered face pointers. Keep the faces alive and unchanged until invalidation. Edits, IME previews, undo, scrolling and rewrapping retain the chain. Call `prepare_fallback` again with updated styles when they change. Calling `prepare` or `prepare_faces` clears the chain. Standalone layouts can use `layout.shape_fallback(dc, base, source, width, gap, direction, styles, chain, target, height, index)`. A positive height selects a window around the target byte. Each resident logical line is resolved as a unit, so one very long line can still be expensive.

For a complete missing-glyph report or a fully formatted block, use `plan.resolve_source(dc, base, area.editor.display().source(), styles, chain)` and pass `plan.spans()` to `area.prepare_formatted`. This reads the whole source. For just a range of complete lines, `plan.resolve_segment(dc, base, text, offset, styles, chain)` accepts a slice starting at document byte `offset`. Both styles and results use document offsets. Reuse the plan across repaints until displayed text, styles or fonts change.

`face.glyph_index(dc, cp)` returns a nominal glyph ID, zero for a missing scalar, or null on invalid input or query failure. `face.has_glyph(dc, cp)` tests for a positive ID. Coverage uses the face's cached OpenType character map (formats 4, 12 and 13), with a BMP-only GDI lookup for legacy fonts. Coverage cannot guarantee a particular emoji sequence or ligature. Windows may still draw a system substitute for a reported gap.

## Grayscale glyphs and CPU drawing

Use `kit.text.glyph` for individual masks and positioned glyphs. A loaded face needs a Windows drawing context to rasterize glyphs. Once cached, a mask can draw into any valid `kit.pixelbuffer.buffer.Pixels` view. This example places a single capital A at x = 12 on baseline 44.

```strata
let mask = face.rasterize_scalar(dc, 65)
if mask == null { return false }
return mask.draw(image.pixels, 12, 44, 0xE0E8FF, 255, clip)
```

- `face.rasterize_scalar(dc, cp)` looks up one nominal Unicode character and returns `null` when absent. Use `face.rasterize(dc, index)` for a glyph ID from that face, including index zero for its missing-glyph shape.
- `mask.data` holds top-down 8-bit coverage from 0 to 255. Read `width` bytes per row and advance by `stride` bytes. Position the top left at `(x + left, baseline - top)`. An empty mask can still have an advance. Check the dimensions before reading the data.
- `mask.draw` blends RGB using coverage and opacity, clipped to the destination and the supplied rectangle. Right and bottom edges are exclusive. For a batch, pass a slice of `glyph.Placement { index, x, baseline }` to `face.draw_glyphs(dc, image.pixels, items, rgb, opacity, clip)`. A failure leaves any earlier glyphs painted.
- The caller supplies absolute positions. Use shaped advances for contextual text. The nominal `advance_x` and `advance_y` omit kerning and shaping. Existing line and paragraph drawing still use native text rendering. The mask path supports grayscale outlines and has no color glyph layers.

Each face lazily caches masks by drawing context and glyph ID. Use a stable pixel mapping on that context. Call `face.glyphs.clear()` when changing the mapping or retiring the context. The default budget is 1 MiB per face for masks and entries, plus a small bucket table. `face.glyphs.set_budget(bytes)` trims the least recently used entries. An oversized glyph returns `null` without evicting existing entries. Reloading the face keeps the budget and clears cached data on success.

Masks are borrowed. Finish drawing or copy their bytes before another lookup can evict them. Reducing the budget, clearing the cache, reloading or destroying the face can also invalidate pointers. Inspect `face.glyphs.count`, `bytes`, `hits` and `misses` to measure reuse.

Run `strata run examples/glyph_bench.str` to compare cold and warm draws of 94 positioned glyphs. The timings include rasterization on misses and CPU blending. They exclude character lookup, layout, clearing the destination and presentation.

## Glyph atlas and texture uploads

`kit.text.atlas` packs grayscale glyphs into CPU-owned A8 pages. It emits ordered, clipped commands for solid rectangles and textured glyphs. The backend handles device creation, texture transfers and draw submission. Run `strata run examples/glyph_atlas.str` to see simulated uploads for initial text, an unchanged frame, a selection change and a one-character edit.

Keep an `atlas.Atlas.new(&mem.heap)` and an `atlas.Batch.new(&mem.heap)` alive between frames. Call `pages.init(512, 512, 4)` once for up to four lazily allocated 512 × 512 pages (1 MiB of texels total, plus metadata). Free the batch and atlas when finished. For a prepared `runs.Paragraph` named `ink`, the frame loop looks like this.

```strata
if !pages.begin_frame() { return false }
defer pages.end_frame()
let clip = atlas.Rect { right: 800, bottom: 600 }
if !batch.build(&pages, &ink, 8, 12, clip) { return false }
loop i in 0..pages.count as i64 {
    var u = atlas.Upload {}
    if pages.pending(i as i32, &u) {
        // Copy the dirty rectangle to the backend before acknowledging it.
        if !upload_texture(&u) || !pages.ack(u) { return false }
    }
}
return submit_quads(batch.quads[0..batch.count])
```

`upload_texture` and `submit_quads` are application hooks. The plain `build` and `build_line` methods emit white foreground masks. For syntax colors, backgrounds, selections and decorations, use `batch.build_spans(&pages, &ink, x, y, clip, paint, spans)` or `batch.build_line_spans` with a `runs.GlyphLine`. The `runs.Paint` and `font.PaintSpan` arguments have the same meaning as in software drawing. Append a custom caret with `batch.add_caret(&pages, paint, caret, clip)`, where both rectangles are `atlas.Rect` values. Each `atlas.Quad` names the page whose texels it samples; its `page` is null for a solid rectangle, which samples none. A glyph with no pixels, such as a space, gets a `Region` whose `page` is null too.

For a prepared text area, replace the build call inside the frame with the following. The editor supplies selection, composition, caret, scroll position and clipping. Retain the snapshot and batch across frames.

```strata
let paint = runs.Paint { rgb: 0xE6E6E6, selection_bg: 0x264F78, ime_rgb: 0x75C6FF }
if !area.build_batch(&ink, &pages, &batch, paint, spans) { return false }
```

On an unchanged frame, `batch.retain(&pages)` validates and pins the previous batch. Rebuild on failure or whenever content, placement, clipping, selection, caret visibility or paint changes. Recoloring existing glyphs can reuse the same page data.

- Read `batch.quads[0..batch.count]` in order. Each command has exclusive right and bottom edges, straight `0xRRGGBB` color in `rgb` and an `opacity` byte. Preserve order across page changes. Sorting by texture can put backgrounds over glyphs.
- For `page == -1`, fill the rectangle with the command color and opacity. No texture is needed. For `page >= 0`, sample that page at the normalized top-down UV edges, multiply coverage by opacity and blend the color over the destination. A one-texel transparent border separates glyphs for bilinear sampling. The software path rounds effective alpha to `(coverage * opacity + 127) / 255` with integer division.
- `pending` returns a borrowed pointer to the first dirty byte. Copy `right - left` bytes per row using `stride` as the source pitch. A new or recycled page needs one full upload. Later writes accumulate one bounding rectangle per page. A stale acknowledgement cannot clear newer writes. Call `invalidate_uploads()` after losing device textures.
- Accessed pages stay pinned until `end_frame()`. Reclamation recycles the least recently used unpinned page. A glyph too large for a page, or a full set of pinned pages, makes a build fail and empties its output. Increase capacity or submit smaller batches with appropriate synchronization. A backend must finish reading borrowed CPU data and protect in-flight texture reads before reusing storage.
- `pages.get(dc, face, index, &region)` looks up a face-specific glyph. A space can return an advance with `page == -1` and no texels. `pages.put(key, index, &mask, &region)` accepts caller-supplied masks in a separate key space. Use a fresh key when the source changes. `pages.valid(region)` checks residency, and `pages.mask(region, &view)` borrows the stored pixels until recycling. Keep the DC mapping stable and reinitialize the atlas if replacing the drawing context or changing its mapping.

## Shaped glyph runs and software paragraphs

Import `kit.text.runs` to inspect the positioned glyphs of a shaped line or paint a paragraph into a CPU pixel buffer. Extract once after layout changes and reuse the snapshot across repaints. For example, given a prepared `paragraph.Layout` named `layout` and an allocated pixel buffer named `image`,

```strata
var ink = runs.Paragraph.new(&mem.heap)
defer ink.free()
if !ink.extract(&layout) { return false }
return ink.draw(image.pixels, x, y, 0xE0E8FF, 255, clip)
```

For a single `font.Line`, use `var ink = runs.GlyphLine.new(&mem.heap)` and `ink.extract(&line, origin)`. Set `origin` to the document byte at which the line begins. Both snapshot types retain their source analyses, so the original layout can be freed after extraction. Keep the drawing context and every externally supplied face alive and unchanged until the snapshot is freed. Failed extraction preserves the previous snapshot.

- `ink.rows[i]` in a paragraph carries the row's `x`, `y`, document range and `line`. Only resident rows are extracted. An ellipsis is a separate synthetic marker with its own offsets.
- `line.runs[0..line.count]` follows visual order. Each run exposes its resolved `face`, bidi `level`, baseline, width and document range. Tabs advance the pen without emitting glyphs.
- `run.glyphs[0..run.count]` exposes face-specific IDs, advances and placement offsets. Each glyph's `x` and `baseline` already include its offsets and are relative to the line's top left. Positive y points down. The half-open UTF-8 cluster range `[start, end)` may cover multiple characters or be shared by several glyphs. RTL runs can have decreasing byte positions.
- Extraction uses Uniscribe to shape script and face segments again, then fits each cluster to the measured layout advances. Supply explicit fallback through `shape_fallback`, `prepare_fallback` or face spans. Automatic Windows font linking is opaque. The snapshot counts glyph ID zero in `missing` and draws that face's missing-glyph shape. A single shaping segment is limited to 65,535 UTF-16 units and 65,535 glyphs.
- Software drawing uses grayscale masks and respects paragraph clips, alignment, baseline shifts, spacing and ellipses. Use `draw` for a single foreground color or `draw_spans` for styled text.

## Software text painting

Both `runs.GlyphLine` and `runs.Paragraph` accept the same sorted, nonoverlapping `font.PaintSpan` ranges as native drawing. Positions use half-open UTF-8 byte ranges in the displayed document. A cluster takes the color and decorations at its first byte. For example, this highlights the first three ASCII characters of an extracted paragraph.

```strata
let spans: [1]font.PaintSpan = [
    font.PaintSpan { start: 0, end: 3, rgb: 0xCEACFF, background: 0x302640, underline: true }]
let paint = runs.Paint { rgb: 0xE6E6E6, selection_bg: 0x264F78, selection_rgb: 0xFFFFFF }
return ink.draw_spans(image.pixels, x, y, clip, paint, spans[0..1])
```

Set `paint.anchor` and `paint.caret` to select text in either direction. Selection replaces the span foreground and background and suppresses its underline and strike. Selected hard breaks get a short highlight at the row edge. The `ime_start` and `ime_end` range draws an underline in `ime_rgb`. An IME underline takes priority over a regular underline. Opacity applies separately to each paint operation. A span background of `0xFFFFFFFF` leaves the destination unchanged.

For an editor, prepare the text area as usual. Retain a `runs.Paragraph.new(&mem.heap)` called `ink` and call `area.draw_pixels(&ink, image.pixels, paint, spans)` each frame. The editor supplies its selection, composition range and focused caret. Supply spans for `area.editor.display()`, including preview text. Clear or repaint the destination behind the editor before drawing. The software path leaves the existing native `area.draw_spans` available.

`ink.update(&layout)` retains glyph rows whose native analyses are still shared with the layout. The editor calls it automatically. Paint-only updates keep the existing row array. On an edit, resize or scroll, unchanged rows can move to new positions and their UTF-8 offsets follow the document. A failed update leaves the previous snapshot usable. Destroy the snapshot before releasing its borrowed faces or drawing context.

After a successful update, `ink.reused` counts retained rows and `ink.count - ink.reused` counts newly extracted rows. Calling `ink.extract(&layout)` forces a fresh snapshot and resets `reused` to zero. A layout rebuilt from scratch can have identical text but different analyses. Reacquire any borrowed row or glyph pointers after updating the snapshot.

Run `strata run examples/glyph_update_bench.str` to compare incremental updates with fresh extraction on the same layout. The benchmark uses 10,000 buffered lines in an 800 × 480 viewport. It reports medians over 31 single-character edits and 31 one-line scrolls. Timings in microseconds cover snapshot creation and replacement. They exclude editing, layout, rasterization, painting and presentation.

## Typography and paragraph boxes

Import `kit.text.typography as ty` alongside `kit.text.paragraph` and `kit.text.font`. Use `layout.format` for a single face, `layout.format_faces` for styled text, or `layout.format_source` for a borrowed editor source. Sizes and offsets are physical pixels.

```strata
var layout = paragraph.Layout.new(&mem.heap)
defer layout.free()
let style = ty.Format {
    width: 320, height: 96, align: ty.Align.Center, vertical: ty.Vertical.Middle,
    line_height: 24, max_lines: 3, overflow: ty.Overflow.Ellipsis,
}
let faces: [1]font.FaceSpan = [
    font.FaceSpan { start: 1, end: 2, face: &face, baseline: font.Baseline.Subscript }]
let paint: [1]font.PaintSpan = [
    font.PaintSpan { start: 0, end: 3, rgb: 0x15345C, background: 0xDCEBFF }]
if !layout.format_faces(dc, &face, "H2O at room temperature", style, faces[0..1]) { return false }
return layout.draw_spans(x, y, 0x303030, clip, 0, 0, paint[0..1])
```

- `Align.Start` follows the paragraph direction. `Left`, `Center`, `Right` and `Justify` are also available. Justification expands spaces on soft-wrapped rows. Each hard paragraph uses its first strong direction, falling back to `direction` for neutral text. Set `auto_direction: false` to force `direction`.
- `Vertical.Top`, `Middle` and `Bottom` position the text within `height`. Zero width or height leaves that axis unconstrained. `line_height` sets a minimum line box, `gap` separates rows, and `before` and `after` add space around each hard paragraph.
- `indent` measures from the leading edge. `first_indent` adds a signed offset on the first row. For a hanging indent, use `indent: 20, first_indent: -20`.
- `letter_spacing` adjusts the distance between cursor clusters. `word_spacing` adjusts spaces. Set `tab_stops` to a strictly increasing slice of positive positions from the row origin and `tab_interval` to a repeating interval beyond the last stop. Layout copies the stops and face ranges.
- Set `wrap: false` for single-line labels. `max_lines` limits visual rows, with zero allowing all rows. `Overflow.Clip` clips to the box. `Ellipsis` shortens text at a cursor boundary and adds a marker. `Visible` allows drawing beyond the box. The caller's clip always applies. Check `layout.truncated` for omitted content and `layout.contains(byte)` before querying its geometry.
- `font.Baseline.Superscript` and `Subscript` scale the requested face to 70% and move its baseline. `PaintSpan` supports `strike`, `underline` and an optional RGB `background`. Selection colors take precedence.

For editable blocks call `area.prepare_formatted(dc, &face, clip, style, faces)`. The viewport supplies width and height. Editing requires wrapping, unlimited lines and either clip or visible overflow. Formatted blocks reflow in full after changes. For large documents use `area.prepare` or `area.prepare_faces` to retain viewport virtualization.

## Multiline text layout

`kit.text.paragraph.Layout` lays out UTF-8 text using a `kit.text.font.Face`. Pass a wrap width and row gap in physical pixels to `layout.shape(dc, &face, text, width, gap, direction)`. A width of zero keeps hard line breaks only. Word wrapping follows native soft-break opportunities and falls back to a cursor cluster for a long unbroken word. A cluster wider than the column gets its own row. CRLF counts as one hard break. LF, CR, NEL, and the Unicode line and paragraph separators also start new rows.

`paragraph.rows_of(&layout)[0..layout.count]` holds the shaped visual rows, their source byte ranges, logical line numbers (zero-based), and vertical positions. Call `layout.draw(x, y, rgb, clip, anchor, caret)` to draw a clipped selection. For a pointer position relative to the text origin, `layout.hit_test(x, y)` returns a caret, null only for a layout with no rows. Keep the whole caret: at a soft wrap, its `upstream` field distinguishes the end of the preceding row from the start of the next. `layout.point(caret)` gives where a caret is drawn, null when the caret is outside the laid-out rows or inside a character; `layout.word_hit(x, y)` gives the word under a point as a `font.ByteRange`, null when there is none. For repeated Up/Down presses, take the point's `x` once and pass that preferred column to `layout.vertical` on each move. `layout.page(caret, down, viewport_height, preferred_x)` moves by a page of visual rows. The viewport height is in physical pixels. `step`, `vertical` and `page` return null when the caret they start from has no point.

Use `font.FaceSpan` to change the family, size or weight within a paragraph. Each range uses sorted, nonoverlapping UTF-8 byte offsets with an exclusive end. A cursor cluster takes the face at its first byte. The faces on each row share a baseline. Wrapping, selection and pointer hits use their measured advances.

```strata
// Draw "CD" in a larger bold face. The caller supplies the loaded base face and DC.
var emphasis = font.Face.new(&mem.heap)
defer emphasis.free()
if !emphasis.load(dc, font.Spec { family: "Segoe UI", size: 24.0, weight: 700 }, scale) { return false }
let faces: [1]font.FaceSpan = [font.FaceSpan { start: 3, end: 5, face: &emphasis }]
var layout = paragraph.Layout.new(&mem.heap)
defer layout.free()
if !layout.shape_faces(dc, &base, "ab CD ef", width, 2, font.Direction.LeftToRight, faces[0..1]) { return false }
return layout.draw(x, y, rgb, clip, 0, 0)
```

The layout copies the ranges. Keep every face loaded at a stable address until the layout is destroyed or the text area is invalidated. For editable text, call `area.prepare_faces(dc, &base, clip, gap, direction, faces)` with ranges for the displayed UTF-8 bytes from `area.editor.display().source()`, including after undo and during IME preview. The host supplies the styling. Undo restores text and selection. Call `area.prepare` to return to the base face throughout.

For syntax colors and underlines, pass sorted, nonoverlapping `font.PaintSpan` ranges to `layout.draw_spans(x, y, rgb, clip, anchor, caret, spans)` or `area.draw_spans(rgb, spans)`. Each range uses half-open UTF-8 byte offsets in the displayed text. A cursor cluster takes the style of its first byte. Ranges can cross soft and hard line breaks. Selection and IME highlighting take precedence, and changing the spans reuses the existing layout.

```strata
// Color "fn" in the displayed text "fn add" and underline "add".
let spans: [2]font.PaintSpan = [
    font.PaintSpan { start: 0, end: 2, rgb: 0xE6AF87 },
    font.PaintSpan { start: 3, end: 6, rgb: 0x9BD8BC, underline: true }]
return area.draw_spans(0xEEEEEE, spans[0..2])
```

The layout owns the shaped rows and borrows the drawing context and face. Destroy it before replacing either. Reflow on changes to width, font, DPI, text, or base direction. The workbench source preview supports drag selection, Shift+arrows, Ctrl+A/C, and wheel scrolling when focused. Run `strata test kit/tests/paragraph.str` to exercise wrapping, selection and caret placement.

## Editable multiline text

`kit.ui.textarea.TextArea` combines paragraph layout with a multiline `kit.text.edit.Editor`. Initialize the document with `area.editor.load(text)`, which clears history only on success. Use `area.editor.replace_range(start, end, utf8)` for one undoable change with half-open UTF-8 byte offsets. Range endpoints cannot split a UTF-8 scalar or a CRLF. The buffer preserves pasted line endings; pressing Enter inserts LF. Backspace and Delete join adjacent logical lines in one edit. Resizing changes only the layout.

For large multiline documents, `area.editor.load_buffered(text)` stores blocks of roughly 4 KiB ending at complete hard breaks. An edit rebuilds the affected blocks and adjusts offsets and line numbers in later block records. Unchanged blocks can be shared during IME preview. A very long line stays in one block. The workbench preview uses this mode.

Use `value.length()`, `value.read(first, last)`, `value.selection()` and `value.contents()` with either storage mode. The `value.text` field is empty in buffered mode. Treat strings as borrowed until the next read or edit. A read across blocks uses a reusable copy buffer, so reserve `contents()` for operations that need the whole document. For line-by-line processing, borrow `let source = area.editor.display().source()` and advance from byte zero by `row.text.len + row.break_bytes` after each `source.line_at(byte)`. A zero break length marks the last line. Reacquire the source after edits.

`area.editor.line_count()` includes the empty final line after a trailing hard break. `area.editor.line_start(number)` returns the UTF-8 byte offset of a zero-based logical line, or null for an invalid number. After preparing the viewport, call `area.go_to_line(number, extend)` to reveal the line and place the caret at its start. Pass `true` to retain the selection anchor. Navigation returns `false` during IME composition or for a missing line.

Call `area.prepare(dc, &face, clip, row_gap, direction)` and `area.draw(rgb)` in the paint handler. Supply the viewport and gap in physical pixels. Route window events through `area.handle(ev, hwnd)`, repaint on `handled`, and use `changed` for committed edits. Use `focus()` and `blur()` as focus changes. Enable window IME while focused and pass `area.caret_rect()` to the window kit when positioning the candidate list. Call `invalidate()` before replacing the drawing surface or font and `free()` at shutdown.

The workbench's `preview.str` is editable session text. Its gutter and highlighting update as you type. Double-click a word to select it across soft wraps. Keep the button down and drag to extend the selection by whole words, including across hard line breaks. Ctrl+Left/Right moves by word across soft wraps, and Ctrl+Backspace/Delete erases to the same word boundaries. A hard line break takes one step. Page Up/Down moves the caret and scrolls the viewport, keeping one visual row of overlap when space allows. Hold Shift with the navigation keys to extend the selection. Tab leaves the editor. Run `strata test kit/tests/textarea.str` for multiline paste, wrap and resize, undo, line joins, and IME composition.

At 8 KiB of displayed text, `TextArea` starts shaping a moving window of complete logical lines. It keeps extra rows above and below the viewport and shares overlapping rows as you scroll. Contiguous loading validates the UTF-8 and records sparse line starts about every 4 KiB. Edits update the affected blocks and shift later checkpoints. Long jumps use these checkpoints to recover document line numbers.

In this mode, `area.layout.bytes`, row byte offsets and logical line numbers cover document coordinates. Row indices, y positions, `area.scroll`, `layout.height` and `layout.width` describe the resident window. Use `area.layout.contains(byte)` before querying offscreen geometry. Set `area.full_layout = true` before preparing if you need exact dimensions for the entire document. Standalone `paragraph.Layout.shape` and `shape_faces` always measure the full source. A single very long logical line still incurs its full shaping cost.

For a single observed edit, the text area reshapes the affected logical lines and reuses the surrounding native glyph layouts. Undo, redo, and inline IME updates carry the same change information. For a width-only change, it keeps each logical line’s full shaping data and the range of widths that preserve its wrap points. When a line crosses that range, it recomputes the breaks and shapes only the new visual spans. During a large layout pass, repeated logical lines and identical wrapped spans can share the same native glyph analysis. The lookup table is local to that pass and checks the UTF-8 bytes, face identities and relative ranges before reusing an entry. Changes to the font, drawing context, direction or row gap require a fresh layout, as do multiple edits since the last layout or a simultaneous edit and width change.

Run `strata run examples/text_layout_bench.str` to measure repeated, mixed, numbered and styled documents up to one million lines. The numbered variant adds a unique suffix to every line. The styled variant adds bold keywords. The million-line numbered and buffered cases use identical text and exercise both storage modes. The benchmark reports buffer load and indexing, initial resident row count, first layout in a 320 × 360 pixel viewport, an indexed jump to the middle line including lookup and layout, median edit and reflow times over nine insertions, a resize to 480 pixels, and the median and worst of nine narrowing steps. Timings are in microseconds. Styled reflow includes shifting the supplied ranges. Document generation, disk I/O, painting and presentation are outside the measurement.

## Editable single-line fields

`kit.text.edit.Editor`, made with `edit.Editor.new(alloc, multiline)`, owns UTF-8 content, a selection anchor and caret, temporary IME composition, and 32 undo steps. Its `value.text` is the committed value and `display()` includes the current IME preview. History stores the removed and inserted UTF-8 bytes for each replacement, along with the selection and caret affinity. Single-line fields use a growable contiguous buffer. An insertion or deletion in the middle shifts the following bytes. An active IME preview uses a separate display buffer. Treat returned strings as borrowed until the next edit. Call `free()` when finished.

`kit.ui.textfield.TextField` supplies drawing and input. Route focused window events to `field.handle`, request a repaint when handled, and use `response.changed` to refilter results or validate committed text. Use the same logical bounds for `handle`, `draw`, and `caret_rect`. The latter returns physical coordinates for `App.set_ime_caret`. Enable inline IME while the field is focused and cancel composition on blur. The workbench search demonstrates the focus lifecycle.

Click or drag to position or select text. Double-click selects a word or a run of whitespace. Drag from that double-click to extend by whole words. Shift extends a selection, Ctrl+Left/Right moves by logical word, and Home/End moves to either end. Ctrl+A/C/X/V and Ctrl+Z/Y perform the usual selection, clipboard, and history operations. Pasting takes the first line and converts tabs to spaces. Long values scroll horizontally to keep the caret visible. Run `strata test kit/tests/text_edit.str` for the editing and clipboard-format tests.
