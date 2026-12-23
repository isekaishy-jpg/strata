# `kit.ui`: interfaces for desktop programs and games

Reference for Strata `v1.10.0`: what the kit holds and what it expects of its caller. For signatures and edge cases, read the modules in [this folder](.), or run `strata doc` on one (`strata doc kit/ui/anim.str`).

Two sets of modules live here. Desktop programs draw with GDI on `kit.window`; [Windows and controls](../../docs/desktop.md) is their guide. Games load screens written in XML and CSS and get back an ordered list of draw commands for any renderer, which is what this page is about.

## Modules

| For desktop programs | |
|---|---|
| `kit.ui.controls`, `chrome` | Rectangles, hit tests, scaling and the drawing of plain controls |
| `kit.ui.textfield`, `textarea`, `textinput` | Single-line and wrapped editors, and what they share: commands, committed text, inline composition |
| `kit.ui.workbench` | Desktop painting, controls and themes in [Ridgeline](../../examples/ridgeline/src/views/render.str) and the [control tests](../../kit/tests/ui.str) |

| For games | |
|---|---|
| `kit.ui.runtime` | `Session`, one screen, loaded, bound, laid out, hit-tested and painted; `ScreenStack` of them |
| `kit.ui.template`, `style` | The XML of a screen, its components and bindings (`DataStore`); the CSS subset and its cascade |
| `kit.ui.layout` | Measuring and arranging; works without a renderer |
| `kit.ui.draw` | `DrawList`, the commands a renderer draws |
| `kit.ui.input`, `window_adapter` | Focus, capture, modals and navigation; `kit.window` events turned into them |
| `kit.ui.controls_rt`, `widgets` | Controls with a `Theme` and their behaviour: text and number fields, lists, drag and drop |
| `kit.ui.virtual`, `outline` | `RealizedList`, which keeps only the visible rows alive; `VirtualTree` |
| `kit.ui.anim` | Transitions along the curves of `kit.math.ease`, stepped by the caller |
| `kit.ui.l10n`, `number` | Message catalogs by locale; reading and scrubbing numbers |
| `kit.ui.label_adapter` | `kit.text.label` as the layout's text measurer |
| `kit.ui.replay` | A software renderer of a `DrawList`, for tests and PNGs |

## A frame

```strata
use kit.text.{atlas, label}
use kit.ui.{draw, input, layout, runtime, template}

// The host owns the text context, the glyph atlas, its images and the draw list.
var lctx = label.Context.new(alloc); defer lctx.free(); lctx.init()
var pages = atlas.Atlas.new(alloc); defer pages.free(); pages.init(512, 512, 2)
var dl = draw.DrawList.new(alloc); defer dl.free()

var data = template.DataStore.new(alloc); defer data.free()
data.set_str("mission.title", "Restore cooling pump")
var hud = runtime.Session.new(alloc, 1); defer hud.free()
hud.load(xml_bytes, css_bytes, host_resolver, &data) catch { ... }   // the bytes may go at once
hud.set_viewport(w_px, h_px, dpi_scale, layout.edges_all(16.0))

// Each frame: input, then data, then paint.
let res = stack.dispatch(ui_event)          // skip the game's own input when res.consumed
for act in hud.actions() { handle_action(act) }
hud.clear_actions()
hud.sync_data(&data)
hud.prepare_layout(&lctx)
pages.begin_frame()
dl.begin(w_px, h_px, dpi_scale)
stack.paint_all(&lctx, &pages, &dl)
upload_and_ack_pending_pages(&pages)        // the host's: the kit never acknowledges an upload
submit_draw_list(&dl)
pages.end_frame()
```

`examples/ui_runtime_min.str` is this as a whole program. `examples/app_settings.str`, `app_inventory.str`, `app_editor.str` and `ui_gameplay_hud.str` are larger screens, and `ui_control_gallery.str` shows the controls.

## What a renderer draws

`dl.commands()` is a list to draw in order, blending straight alpha (`src_alpha`, `1 - src_alpha`).

| | |
|---|---|
| **Space** | Physical pixels, the origin top left, `+y` down. `PxRect` holds its left and top edges and not its right and bottom |
| **Colour** | sRGB `0x00RRGGBB` with straight alpha 0 to 255, a group's opacity already in it |
| **`Solid`, `Image`** | Already cropped to `cmd.clip`, an image's UVs with it. Images are the host's, by `ImageId`: sRGB RGBA, straight alpha, tinted by `cmd.color`, UV `(0, 0)` top left |
| **`Text`** | `dl.quads(&cmd)` gives the glyph quads, and the renderer must scissor to `cmd.clip`. A quad's page is 8-bit coverage, tinted by `quad.rgb` at `coverage * quad.opacity / 255`, good while its generation matches; a quad with no page is a solid rectangle |

Slices from `commands` and `quads` last until the list next changes. `begin` keeps the memory, so a warm frame allocates nothing. A refused `begin`, `push_image` or `push_nine_slice` gives false and adds nothing; popping a clip or an opacity that is not there gives false.

## What to rely on

- **One tree.** A node is painted, clipped and hit-tested by the same pixel rectangle, at any scale.
- **Reloading is safe.** `Session.reload` checks the markup, styles, resources and ids beside the live screen and swaps only when all are good.
- **Sharing.** Many sessions may share one text context, atlas and draw list; a session leaves the host's clips and opacities as they were.
- **One thread** owns the interface and its preparation.

## Limits

- No accessibility bridge: `Session.snapshot()` gives the host the screen's meaning to build one from.
- `controls_rt.TextField` takes committed text only. Inline composition is in the desktop editors.

## Tests

`powershell -ExecutionPolicy Bypass -File tests/run_game_ui_3.ps1` runs the suites in both builds, the examples and the images they write; `tests/run_ui_vector_suites.ps1` the kit's and `kit.vector`'s suites alone.
