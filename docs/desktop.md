# Windows and controls

[Strata](../README.md) · [Language reference](../REFERENCE.md)

The [window example](../examples/window_app/) shows the event loop, [Color Mixer](../examples/color_mixer/) uses Win32 controls, and [Ridgeline](../examples/ridgeline/) draws its own window, Markdown reader and Strata editor. Run any of them from the repository root.

~~~powershell
strata run examples/window_app
strata run examples/color_mixer
strata run examples/ridgeline
~~~

## Explore Ridgeline

To open the benchmark report directly, run `strata run examples/ridgeline -- docs/benchmarks.md` from the repository root.

Open the Strata checkout with Ctrl+Shift+O. Select `ROADMAP.md` to filter milestones, a `.str` file to edit source, or [docs/benchmarks.md](benchmarks.md) to compare measurements. **Bench** follows the selected group and lets you change the baseline and result independently. Ctrl+F filters row names. Switch to **Document** for the generated Markdown.

Run `python -I tools/measure.py --table` from the repository root to regenerate the report from measurements recorded on this machine. It replaces the file. The active tab follows changes when live reload is enabled. Ctrl+R refreshes it manually. See the [viewer guide](../examples/ridgeline/README.md#benchmarks) for units and missing data.

## Event loop and input

For a desktop app, import `kit.window.run`, make an `App` with `run.App.new(alloc)` (it, its event queue and its windows' state come from that allocator; `free` it at the end), and implement `ready`, `event`, and `frame` on your handler. Use `ControlFlow.Wait` for an event-driven UI, `WaitMs(n)` for periodic updates, or `Poll` for continuous frames. The first frame has a zero delta. Each window has a stable ID, and each member of the event queue carries its window ID. On the second press of a Windows double-click, the usual `MouseDown` event has `double_click` set to true. A handler can set `cx.close_on_request = false` to decide when to close a window. For a custom loop, `kit.window.app` exposes `poll` and `wait` directly. Create, drive, and destroy an app on the same thread.

For worker-driven updates, create a `WakeProxy` with `a.waker()` on the app thread and give one proxy to each worker. Publish the work to your synchronized queue, then call `proxy.wake()`. The app receives `EventKind.Wake` with window ID 0, including in `ControlFlow.Wait`. Several signals can produce one event, so drain your work queue when it arrives. Each worker calls `proxy.free()` when finished. A proxy can safely outlive its app.

For mouse-look, `a.set_raw_mouse(id, true)` enables `RawMouseMotion(dx, dy)` in relative device counts while the window receives foreground input. Ordinary pointer events continue to carry client coordinates. The method returns false if another consumer already registered the native mouse.

For text editors, `a.set_ime_enabled(id, true)` enables inline composition. Display `ImePreedit(text, cursor)` as temporary text and insert `ImeCommit(text)` once. Clear temporary text on `ImeEnded` and continue accepting ordinary `Char` events. The cursor is a UTF-8 byte offset or -1 when unavailable. Copy event text you need beyond the next successful poll or wait, or beyond app destruction. Use `a.set_ime_caret(id, x, y, width, height)` to place the candidate list at the caret in physical client pixels.

Give each window a runtime icon with `WindowConfig.icon`. Use `run.WindowIcon.Rgba(width, height, bytes)` for tightly packed, top-down RGBA8 with straight alpha, or `run.WindowIcon.IcoFile(path)` for a Windows ICO file. Relative paths resolve from the process working directory. The kit creates the small and large native icons before the window appears, so the input bytes can be released when creation returns. To replace the pair, call `a.set_icon(id, icon)`. A failed replacement preserves the previous icon. Pass `run.WindowIcon.SystemDefault` to reset it. Windows draws the small icon in a native title bar. Apps with custom chrome draw any in-content icon themselves. The executable's Explorer icon is a separate build resource.

Build the runnable [window app example](../examples/window_app/src/main.str) with `strata build` from `examples/window_app`. Press Space to change its title or Esc to close it.

## Window frames and captions

For an app-drawn frame, set `WindowConfig { custom_chrome: true }`. The app draws the entire client surface. Call `a.set_titlebar_drag_area(id, height, left, right)` to make the top band draggable and reserve space at either end for buttons or other controls. Measurements are physical client pixels. Update them when the scale factor changes. Windows handles moving the window and resizing its edges. Use `minimize`, `maximize`, `restore`, and `request_close` for custom buttons. A close request reaches the app's usual confirmation handler. Cancel an in-progress button press on `MouseCaptureLost`.

Set `WindowConfig.corner_style` to `run.CornerStyle.SystemDefault` (the default), `Square`, or `Rounded`. This controls the outer shape of both custom and native frames on Windows 10. To change a live window, call `a.set_corner_style(id, run.CornerStyle.Rounded)`. Explicit styles use a Win32 window region. Rounded corners use an 8-DIP radius. Maximizing or entering fullscreen uses the full available rectangle, and restoring the window reapplies its selected shape.

## Drawing and presenting pixels

For CPU rendering, import `kit.pixelbuffer.buffer` to use a `PixelBuffer` on its own. Images are top-down, with one opaque `0x00RRGGBB` word per pixel. `pixels.row(y)` returns a writable slice and `pixels.stride` counts words per row. Resizing to new dimensions clears the image. An allocation failure leaves the old image usable.

To display the image, import `kit.pixelbuffer.presenter`, which also exposes the buffer types. The following function attaches an image to an existing window.

```strata
use kit.pixelbuffer.presenter
use kit.window.run

// Store image in app-owned state that lives as long as the paint handler.
fn attach_image(a: *run.App, id: run.WindowId, image: *presenter.PixelBuffer) -> bool {
    if !image.resize(320, 180) { return false }
    image.pixels.clear(0x182534)
    image.pixels.fill_rect(24, 24, 72, 72, 0xFF7744)
    return presenter.attach(a, id, image)
}
```

The Windows presenter scales the image to fill the client area on exposure and during live resize. After editing pixels on the UI thread, call `a.request_redraw(id)`. Close the window or call `a.clear_paint_handler(id)` before moving or destroying an attached buffer.

For a UI that lays itself out at the current client size, register `a.set_paint_handler(id, draw, data)`. This low-level window hook supplies a borrowed native window DC. The software kit's `GdiSurface` provides a reusable offscreen bitmap with both a CPU pixel view and a GDI drawing DC for text. Resize it to the dimensions in `run.PaintCanvas`, draw the full scene, then call `surface.present(canvas)`. Keep callbacks limited to drawing, and keep their data alive until the handler is cleared or the window closes.

In Ridgeline, follow [the drag area](../examples/ridgeline/src/app/input.str), [caption drawing](../examples/ridgeline/src/views/toolbar.str) and [window commands](../examples/ridgeline/src/app/commands.str). The [window tests](../kit/tests/window_app.str) exercise native hit testing, client dimensions, resizing and lost capture.

## Workbench controls

Press Ctrl+, in Ridgeline to open [Settings](../examples/ridgeline/src/views/preferences.str). Change the editor font size, line numbers or indentation guides and switch themes under Workspace. The [developer guide](../examples/ridgeline/DEVELOPMENT.md) traces input through the model to a native paint pass.

Import `kit.ui.workbench as ui`. Keep one `ui.State` and one `ui.Painter` per window. Describe the visible controls as a slice of `ui.Control` values in tab order. Give each control a stable positive ID and bounds in logical pixels. The last control in the slice is on top when controls overlap. Use `ui.rect`, `take_top`, and `take_left` to divide the space.

Pass window events to `state.handle(items, ev, scale)`. Apply the action identified by `response.activated` when it is not null, and request a redraw when the response or application state changes. A control's `id` is optional: one without an id, such as a caption, is never hovered, focused or activated. `state.hovers(id)`, `focuses(id)`, `presses(id)` and `holds(id)` tell a renderer how to draw each control. Tab and Shift+Tab move focus, Enter activates, and Space activates on release. Disabled controls are skipped. A lost mouse capture cancels a press.

In the synchronous window paint handler, call `painter.begin(canvas)`, draw the background and controls with the same layout used for input, then call `painter.present(canvas)`. `ui.Theme {}` provides the dark palette and `ui.light_theme()` the light palette. Theme fields are RGB values. When finished, destroy the painter after its window closes. The current renderer targets the Windows software presenter.

For custom window chrome, import `kit.ui.chrome`. Call `chrome.titlebar(width, tabs_width)` with logical dimensions. Its layout supplies the app mark, identity, tabs, and caption-button bounds. Use `bar.set_drag_area` on creation, resize, and scale changes so tabs and caption buttons receive ordinary pointer input. Add the controls returned by `bar.button` to the same input list as the tabs, draw them with `chrome.draw_command`, and handle their actions through the window kit. The app supplies its mark, labels, and navigation. Use `painter.theme_choice` to draw a selectable preview of a palette.

For a compact desktop caption with a centered command field, use `chrome.workspace_bar(width)` or supply dimensions in logical pixels with `chrome.workspace_bar_sized(width, chrome.WorkspaceBarSize { height: 40, button_width: 46, field_width: 360, field_height: 28 })`. Use its `field` as a control's bounds, draw the caption with `bar.draw_workspace`, and position the content below `bar.bounds.h`. The field contracts as space runs out. The blank space on either side supports native dragging and double-click maximize. The [command field test](../kit/tests/ui.str) routes text and IME composition to the field before handling arrow keys, Tab, Enter or Escape. The same suite covers fractional-scale caption buttons and editable text with mixed face and paint spans.

Run `strata test kit/tests/ui.str --both`, `strata test kit/tests/textarea.str --both` and `strata test kit/tests/window_app.str --both` at the repository root. Run `strata test --both` inside `examples/ridgeline` for the application tests.

See [Fonts, text layout and editing](text.md) for shaping, wrapping, selection and editable fields.
