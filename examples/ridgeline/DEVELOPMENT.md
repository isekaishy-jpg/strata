# Reading and changing Ridgeline

Ridgeline is a native Windows program built with Strata 1.8.5. Start with the matching checkout’s `REFERENCE.md` for the language and `SPEC.md` for semantics. Verify library signatures against the actual `kit` and `std` sources used by your compiler. Some older examples predate these APIs.

## Source layout

Start at [src/main.str](src/main.str) for startup, the native window and the frame timer. For a change to a specific feature, open the folder that owns it.

| Folder | Responsibility | Starting points |
| --- | --- | --- |
| [app](src/app) | Route user actions, switch projects and react to changes on disk | [Input](src/app/input.str), [commands](src/app/commands.str), [projects](src/app/projects.str), [monitor](src/app/monitor.str) |
| [model](src/model) | Manage tabs, editor state, Markdown parsing and source highlighting | [Workspace](src/model/workspace.str), [tabs](src/model/tabs.str), [roadmap](src/model/roadmap.str), [benchmark parser](src/model/bench.str), [syntax](src/model/syntax.str) |
| [storage](src/storage) | Read and write files, browse folders and encode saved state | [Files](src/storage/files.str), [explorer](src/storage/explorer.str), [picker](src/storage/picker.str), [session](src/storage/session.str), [settings](src/storage/settings.str) |
| [ui](src/ui) | Define shared controls, colors, sizes and hit targets | [Widgets](src/ui/widgets.str), [palette](src/ui/palette.str), [geometry](src/ui/geometry.str), [IDs](src/ui/ids.str) |
| [views](src/views) | Lay out and draw each part of the window | [Render](src/views/render.str), [reader](src/views/reader.str), [benchmark comparison](src/views/benchmarks.str), [editor](src/views/editor.str), [sidebar](src/views/sidebar.str), [toolbar](src/views/toolbar.str), [preferences](src/views/preferences.str) |
| [testing](src/testing) | Provide helpers shared by the tests beside each implementation | [Temporary directories](src/testing/test_support.str) |

Import a module using its path below `src`, for example `use model.tabs.View`. Use `test use testing.test_support` for test fixtures. Keep Strata source files on LF line endings, as configured in `.gitattributes`. The text editor still preserves the newline convention of files you open.

## Follow a single interaction

Try **Open folder**, then expand a directory and select a source file.

1. [main.str](src/main.str) owns the window lifecycle. The desktop handler forwards native events to [input.str](src/app/input.str). The window kit owns the icon, title and paint callback.
2. [commands.str](src/app/commands.str) receives actions from keyboard shortcuts and clickable controls. [ids.str](src/ui/ids.str) converts indexed control IDs into a `Target` choice. Follow the exhaustive `match` from `Entry(n)` to the bounds-checked tree lookup. An outdated index can arrive after a refresh.
3. [explorer.str](src/storage/explorer.str) builds directory snapshots. The Windows shell dialog is isolated in [picker.str](src/storage/picker.str). The COM methods use the object pointer as their first argument. Each acquired interface needs one matching release.
4. [workspace.str](src/model/workspace.str) resolves the path, deduplicates existing tabs, and activates a [Tab](src/model/tabs.str). The Syntax scanner spans and symbol names refer to UTF-8 source. Rescan after the text revision or syntax colors change.
5. [render.str](src/views/render.str) draws the frame and rebuilds the interactive controls. Look in [editor.str](src/views/editor.str) for the viewport, guides and line numbers, [reader.str](src/views/reader.str) for Markdown and milestones, and [preferences.str](src/views/preferences.str) for the modal panel.

## Ownership and persistence

| Data | Owner and lifetime |
| --- | --- |
| CSS, banner and command-line path | The asset arena in `main` lives through shutdown. |
| Current tab | A borrowed pointer into the set of individually allocated tabs, or the persistent blank tab. Moving the vector of pointers leaves tab addresses stable. |
| Parsed Markdown | Each tab owns its snapshot arena. Keep the previous snapshot alive while mapping expanded rows and the scroll marker onto a new parse. |
| Source baseline | The tab’s original arena stores the last saved text and filename. Copy both before releasing the previous arena. |
| Drawing scratch space | `w.tmp` is reset during painting. Keep persistent strings in their owning arena. |
| Test files | A test creates a unique temporary directory with [test_support.str](src/testing/test_support.str). Defer its removal before destroying the allocator it uses. |

[projects.str](src/app/projects.str) still writes the `Ridgeline4` session format. The explicit numeric values of `View` and `Filter` are part of the format. The project header guards against a mismatched folder. Keep the saved caret, anchor and viewport independent. [session.str](src/storage/session.str) handles UTF-8 byte columns and changes to line endings. A saved session with zero tabs is a valid user choice.

[monitor.str](src/app/monitor.str) polls for changed files. The reader retains its last good snapshot on a failed read. An external edit to a dirty source file raises a conflict. In [workspace.str](src/model/workspace.str), `save_to` returns `void ! SaveError` so a caller can handle a conflict without a dialog. [files.str](src/storage/files.str) stages the write beside the destination, verifies the bytes and rechecks the timestamp before renaming. There is still a short race between that check and the Windows rename.

## From a report to a comparison

The Strata repository generates `docs/benchmarks.md` with `tools/measure.py --table`. The file contains second-level group headings, unit notes and pipe tables with an empty top-left cell. The [parser](src/model/bench.str) borrows text from the tab's Markdown snapshot and stores parsed numeric values in the same arena. A missing value or `~0` stays distinct from zero. The [renderer](src/views/benchmarks.str) compares one pair per row, so the units never cross rows.

`View.Bench` has session value 19. The optional `B` record stores keys derived from the group and column names. This keeps a selected reference stable as versions are added. The two non-code scroll slots hold the document position and its alternate view. When a table disappears the tab falls back to Document. The [monitor tests](src/app/monitor.str) exercise regeneration and unreadable files. [Project tests](src/app/projects.str) reopen the same folder after a column moves.

## Asset lookup

[main.str](src/main.str) resolves the asset folder from the executable path. It checks for a local stylesheet first, then checks the project manifest for standard Strata build paths. A standalone executable uses [the built-in CSS](src/ui/palette.str) when the stylesheet is missing, unreadable or empty. Ridgeline opens the window before applying its optional icon. The [packaging script](build.ps1) keeps distribution copies separate from developer builds so edits to project CSS take effect on the next launch.

## Testing changes

Run the commands in [README.md](README.md) from the package root. Tests live beside the implementation. Use `test use` and `test fn` for dependencies and helpers used only by tests. The native render test draws offscreen using a real GDI surface and the packaged CSS and artwork.

For a session change, start with the two-project test in [projects.str](src/app/projects.str). For a rendering change, check a real window as well as the offscreen assertions. Exercise both a compact and a wide window, resize the window, and confirm that the folder picker, Save As and unsaved-change prompts behave correctly. Automated tests use the `Dialogs` callbacks in [workspace.str](src/model/workspace.str) to choose or cancel paths and answer save prompts. File reads, conflict checks and staged writes still run against real temporary files. The hidden window tests in [main.str](src/main.str) supply an isolated settings directory and exercise the window lifecycle.

To run the entry module’s tests under Rails, include `--test` in `strata rails --memory --native --test src/main.str`. Omitting that flag when targeting a single file can launch the GUI. For coverage, use `strata rails --audit` at the package root. Add the reached and total counts across modules, including those listed as fully covered. Divide the two sums to get the statement coverage rate. The strict audit flags every module with any uncovered statements, even when the overall rate exceeds 90%.

Track Ridgeline defects in [BUGS.md](BUGS.md) alongside their regression tests. Reproduce suspected Strata toolchain defects in a minimal standalone program before filing them in Strata’s tracker. Leave the standard library untouched.
