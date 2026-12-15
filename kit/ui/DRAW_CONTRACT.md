# `kit.ui.draw` — Renderer Contract (UI 1)

`kit.ui.draw` produces a flat, ordered list of physical-pixel 2D draw commands (`DrawList.commands()`) independent of Vulkan, GDI, or any window handle.

## Coordinate, Color & UV Conventions

| Property | Convention |
| --- | --- |
| **Screen origin** | Top-left `(0, 0)`, `+x` right, `+y` down. |
| **Physical bounds** | `PxRect { left, top, right, bottom }` — half-open `[left, right) × [top, bottom)`. Edges are snapped once from logical `controls.Rect` via `controls.px(v, scale)`. |
| **Color space & alpha** | `Color { rgb: u32, a: u8 }` is **sRGB `0x00RRGGBB`** with **straight alpha** `0..255`. Effective group opacity is already folded into `cmd.color.a` (and into each `atlas.Quad.opacity`). |
| **Image textures** | Caller-owned `ImageId` (`distinct u64`). Top-left texel origin `(0, 0)`, normalized UVs `(0, 0)` top-left to `(1, 1)` bottom-right. Texels are **sRGB RGBA straight alpha**, modulated by `cmd.color`. |
| **Text / glyph pages** | `CmdKind.Text` references `dl.quads(&cmd) -> []atlas.Quad`. Non-null `quad.page` samples **single-channel A8 coverage** from that glyph page (validated against `quad.generation`), tinted by `quad.rgb` with alpha `(coverage * quad.opacity) / 255`. `quad.page == null` draws a solid rectangle using `quad.rgb` and `quad.opacity`. The UI kit never acknowledges atlas uploads. |
| **Clipping & UVs** | `CmdKind.Solid` and `CmdKind.Image` are **pre-cropped** to `cmd.clip` (with `Image` UVs linearly cropped to match). `CmdKind.Text` preserves original glyph UVs; the renderer **must scissor** against `cmd.clip`. |

## Command Stream & Lifetimes

- Submit commands strictly in slice order (`0..cmds.len`) with standard straight-alpha blending (`src_alpha`, `1 - src_alpha`).
- `Cmd` stores `(first_quad, quad_count)` indices into `DrawList.text_quads` (never raw pointers).
- Slices from `dl.commands()` and `dl.quads(&cmd)` remain valid until the next mutating call (`push_*`, `begin`, `clear`, `free`).
- `dl.begin(w, h, scale)` resets lengths without freeing capacity; pre-reserved or warm frames perform **0 heap allocations**.
- Invalid `begin`, `push_image`, or `push_nine_slice` calls return `false` without emitting partial commands or corrupting the list. `pop_clip` / `pop_opacity` underflow returns `false` and preserves the root clip / opacity `255`.

## Sample Command Output (`examples/ui_panel.str` at 1280×720, 125% scale)

```text
Emitted 13 draw commands (3 text quads):
  [0..8]  Image (9 nine-slice pieces sharing snapped edges [25, 38, 338, 350] x [25, 38, 123, 135], clip=[0,1280)x[0,720))
  [9]     Image (key icon bounds=[40,70)x[43,73), clip=[38,338)x[38,123), uv=[0.25..0.375]x[0..0.125])
  [10]    Solid (progress track bounds=[40,335)x[93,108), clip=[38,338)x[38,123), rgb=0x101820 a=255)
  [11]    Solid (progress fill  bounds=[43,233)x[95,105), clip=[38,338)x[38,123), rgb=0x56D6A8 a=255)
  [12]    Text  (3 atlas.Quads: 2 glyph quads page=0 gen=1 + 1 solid rule page=null, clip=[38,338)x[38,123))
```
