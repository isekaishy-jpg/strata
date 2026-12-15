# Strata Game UI Runtime Guide (`kit.ui.runtime`)

This guide covers the single recommended path for loading authored XML/CSS screens, binding live game state, routing input, draining typed actions, and painting via the existing `kit.ui.draw` `Solid` / `Image` / `Text` command stream.

## Minimal Copyable Host Loop

```strata
use kit.text.{atlas, label}
use kit.ui.{draw, input, layout, runtime, template}

// 1. Host owns text context, glyph atlas, device images, and DrawList:
var lctx = label.Context.new(alloc); defer lctx.free(); lctx.init()
var pages = atlas.Atlas.new(alloc); defer pages.free(); pages.init(512, 512, 2)
var dl = draw.DrawList.new(alloc); defer dl.free()

// 2. Load one or more Sessions (source bytes may be freed immediately after load):
var data = template.DataStore.new(alloc); defer data.free()
data.set_str("mission.title", "Restore cooling pump")
var hud = runtime.Session.new(alloc, 1); defer hud.free()
hud.load(xml_bytes, css_bytes, host_resolver, &data) catch { ... }
hud.set_viewport(w_px, h_px, dpi_scale, layout.edges_all(16.0))

// 3. Per-frame loop:
//    a) Route input through Session / ScreenStack; skip gameplay when res.consumed == true.
let res = stack.dispatch(ui_event)
for act in hud.actions() { handle_action(act) }
hud.clear_actions()

//    b) Update live bindings in place (no XML/CSS reparse):
hud.sync_data(&data)
hud.prepare_layout(&lctx)

//    c) Paint into shared Atlas frame and DrawList (host uploads & acks pages):
pages.begin_frame()
dl.begin(w_px, h_px, dpi_scale)
stack.paint_all(&lctx, &pages, &dl)
upload_and_ack_pending_pages(&pages) // host / Vulkan renderer responsibility
submit_draw_list(&dl)
pages.end_frame()
```

## Key Contracts & Ownership Rules

- **Renderer contract**: Unchanged three-kind ordered stream (`Solid`, `Image`, `Text`) in physical half-open `PxRect` coordinates with sRGB straight alpha (`kit/ui/DRAW_CONTRACT.md`). `Session.paint` uses `push_*_px` helpers directly from `Node.px_rect` so painted bounds, clip bounds, and hit-test bounds match identically across `75%`–`225%` DPI.
- **Shared atlas & DrawList**: Multiple `Session`s (or `ScreenStack` layers) share one `label.Context`, one `atlas.Atlas`, and append into one `draw.DrawList` without clobbering host clip/opacity stacks or prior commands. `kit.ui` never calls `pages.ack()`.
- **Safe hot-reload**: `Session.reload(xml, css, host, &data)` validates markup, CSS, resources, actions, and duplicate IDs in a staging `Screen` before swapping. On failure, the live screen remains intact and interactive.
- **Virtualization (`kit.ui.virtual`)**: `RealizedList` and `VirtualTree` maintain a bounded pool of live `RealizedSlot` + `label.Label` instances (`<= visible_rows + 2 * overscan`) over 10k–100k+ host records, clearing stale state on every recycle.
- **Threading**: Single-threaded UI/render-prep ownership (matching `kit.text.atlas` and `kit.text.label`).

## Example & Verification Map

| Deliverable | Source Path | Command |
|---|---|---|
| Minimal Runtime (Stage 1) | `examples/ui_runtime_min.str` | `strata run examples/ui_runtime_min.str` |
| Control Gallery (Stage 5) | `examples/ui_control_gallery.str` | `strata run examples/ui_control_gallery.str` |
| App A: Pause, Settings & Rebinding (Stage 6) | `examples/app_settings.str` | `strata run examples/app_settings.str` |
| App B: 10k Inventory & Transfer (Stage 8) | `examples/app_inventory.str` | `strata run examples/app_inventory.str` |
| App C: 20k Resource Editor (Stage 9) | `examples/app_editor.str` | `strata run examples/app_editor.str` |
| Gameplay HUD & Localization (Stage 10) | `examples/ui_gameplay_hud.str` | `strata run examples/ui_gameplay_hud.str` |
| Performance Benchmarks (Stage 11) | `examples/ui_bench_v3.str` | `strata run examples/ui_bench_v3.str` |
| Codex Renderer Handoff Fixture (Stage 12) | `examples/ui_codex_fixture.str` | `strata run examples/ui_codex_fixture.str` |
| Complete Noninteractive Runner | `tests/run_game_ui_3.ps1` | `powershell -ExecutionPolicy Bypass -File tests/run_game_ui_3.ps1` |

## Known Gaps / Scope Boundaries
- OS-level accessibility bridges (UI Automation) are outside this kit; `Session.snapshot()` provides the read-only host semantic model.
- IME preedit rendering inside `controls_rt.TextField` relies on host-fed committed UTF-8 strings (OS IME hooks live in `kit.window` / `kit.text.runs`).
- Desktop live-window presentation is left to host applications (`kit.window` + Vulkan or `kit.ui.replay` software presenter).
