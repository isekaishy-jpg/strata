# Ridgeline 6.1.0

Ridgeline is a native Windows x64 roadmap reader, benchmark viewer and Strata source editor. Run `strata run examples/ridgeline` from the Strata repository root. With the portable package, start **Ridgeline.exe** from the extracted folder. It also works by itself with built-in light and dark colors, a plain banner and the system icon. The portable package includes the illustrated banner, custom icon and editable stylesheet. No browser, server, package manager or compiler is needed to run it.

[Source layout](DEVELOPMENT.md#source-layout) · [Apache License 2.0](LICENSE) · [Bug log](BUGS.md)

## Window and navigation

Drag the app's name or an empty part of the title bar to move the window. Use the top-right controls to minimize, maximize, restore or close. The circular theme button switches the current view between light and dark. Each project remembers the reader and editor themes separately. Code starts dark and Markdown starts light. To customize the colors, edit `theme.css` next to the executable and reopen Ridgeline. The app uses Strata’s CSS subset. Without a stylesheet it loads the built-in palettes.

## Settings

Use the gear on the title bar or press **Ctrl+,**. Changes appear immediately. Choose **Done**, click outside the panel or press **Esc** to close it. Use Tab and Shift+Tab to move between controls and Space to activate one.

**Editor** lets you set the code font to 12–24 px and choose 2, 4 or 8 spaces per indent. The column ruler starts off. Choose 80, 100 or 120 to show it if the column fits. Indentation guides, line numbers, active-line shading and auto-indent each have their own switch. Changing these preferences leaves existing source text untouched.

**Workspace** has separate dark themes for the reader and editor, saved with the current project. You can hide the roadmap banner, start newly opened roadmaps in Document view, disable live reload or stop remembering searches. With live reload off, use Ctrl+R to refresh a file. Changes on disk still trigger conflict checks for source files. Turning off search history ignores saved queries and omits them from future session saves. Previously saved sessions keep their existing entries until rewritten.

General preferences are shared across projects and saved in `%LOCALAPPDATA%\Ridgeline\settings.txt`. **Reset defaults** resets both settings pages and the current project's themes. Open files and edits stay in place.

## Projects and tabs

Choose **Open folder** (Ctrl+Shift+O). Ridgeline remembers the selected folder locally in `%LOCALAPPDATA%\Ridgeline\last-folder.txt`. On first launch it starts in `%USERPROFILE%\Documents\GitHub\strata` if available. You can also pass a directory or file as the first command-line argument. A command-line location applies to that launch.

The **Files** sidebar lists Markdown, text and Strata source. Select **All**, **Docs** or **Code**. Click a folder to expand or collapse it. The up arrow moves to the parent folder. The refresh button or F5 rescans the list. The sidebar automatically checks for changes in expanded directories. It skips symlinks, junctions, version control metadata and node_modules. The tree shows .md, .markdown, .mdown, .mdx, .txt and .str files.

Ridgeline opens ROADMAP.md first, followed in priority by README.md or another top-level document. Click a file to open a tab. Choosing the same path again selects the existing tab. Changing folders switches to that project’s own tabs. Switch the sidebar to **Outline** for headings, sections or code symbols. Hover over a tab or file for its full path.

Each tab keeps its own search, position, filters and editor history. Use Ctrl+Tab or Ctrl+Shift+Tab to cycle tabs, or use the arrows or mouse wheel over a crowded tab bar. The + button creates an empty Strata source tab. An orange dot indicates unsaved changes. Click × or press Ctrl+W to close the current tab. Closing a modified tab prompts you to save or discard the edits. Closing the last tab leaves an empty workspace for that folder.

### Pick up where you left off

When you switch folders or close the window, Ridgeline records the open files in order, the active tab, the Files or Outline sidebar, expanded folders, filters, search terms and view positions. Reopen the same folder to pick up your session. Markdown remembers the reading position, current view, task filter, selected section and expanded milestones. The editor remembers your selection and the top visible line independently, including when you scroll away from your cursor.

Sessions are local text files in `%LOCALAPPDATA%\Ridgeline\sessions`. They contain paths and view settings. File contents come from disk each time. Files that are no longer available are skipped. You can reset sessions by moving the session files elsewhere while Ridgeline is closed.

Save an untitled buffer to a file if you want it back. Before switching projects or exiting with unsaved edits, choose Yes to save, No to discard or Cancel to keep working. Undo history ends when a tab closes or you leave its project. An unexpected shutdown can lose changes since the last normal exit or project switch.

By default the active file follows changes on disk. Returning to a background tab checks it again. If external edits conflict with your unsaved work, save a separate copy with **Save as**.

## Roadmap

**Milestones** opens on unfinished work. Filter with All, Open or Done. Select a section, click a milestone for details or use Next open. The sidebar reports completed tasks over the total in each section. The overall percentage always refers to the entire document. Recognized Strata paths in milestone titles have an Open button for the first source file, resolved relative to the Markdown file.

**Document** reads the original sequence, with an outline and a Progress log shortcut when that heading exists. Click a paragraph to copy its Markdown source line. Use Ctrl+F to search. Enter or F3 advances to the next matching line. Shift+Enter or Shift+F3 goes back.

The native reader focuses on headings, task lists, bullets, strong text, inline code and fenced blocks. In Document view, tables, links, images and HTML remain text. The task index uses one task per list line and ignores fenced examples. It counts both lowercase and uppercase checked boxes, including nested and ordered tasks. The Markdown document is read-only. Ridgeline follows the file by path and checks its modification time about once a second. While a file is unavailable the last readable snapshot stays on screen.

## Benchmarks

Open `docs/benchmarks.md` from the Strata checkout. **Bench** opens automatically when the file contains a generated table. Choose a group above the table or in **Outline**. Ctrl+F filters its row names and Esc clears the filter. **Document** shows the underlying Markdown in the same tab.

Use the arrows around **Baseline** and **Result** to compare two Strata versions or a reference implementation. The default pair is the last two Strata columns where available. Moving onto the other selected column swaps the two. Each row shows `100 × (result − baseline) / baseline`. Green means lower and orange means higher. Bars share a scale within the filtered group. Each group explains its own units.

A dash marks an absent measurement or an unavailable comparison. A value of `~0` is below measurement precision. Ridgeline skips percentage calculations for approximate or missing values and zero baselines. A group with a single column shows the recorded values alone.

To refresh the report from saved measurements for the current machine, run `python -I tools/measure.py --table` in the Strata repository root. This rewrites the Markdown. Ridgeline watches the active file and remembers the group, column names, scroll position and optional search per project. Use Ctrl+R to reload manually.

## Strata source

**Code** returns to the last active source tab or opens an editable sample. Use Open file to load a .str file or New to start blank. Switch between the roadmap and your current buffer without losing edits. The Outline sidebar lists types, functions and named tests. Click a symbol to jump to it. The editor wraps long lines and numbers logical lines. Vertical guides mark your configured indentation width. The current block and line use brighter colors. An optional vertical ruler marks the column chosen in Settings. The status bar shows your location, line count, encoding and line endings. Syntax colors update as you type. The colors are lexical hints. Use the Strata compiler for diagnostics.

| Keys | Action |
| --- | --- |
| Ctrl+, | Open Settings |
| Ctrl+Shift+O | Choose a project folder |
| Ctrl+Tab / Ctrl+Shift+Tab | Next / previous tab |
| Ctrl+W | Close tab |
| Ctrl+B | Switch between Files and Outline |
| F5 | Refresh folder contents |
| Ctrl+O / Ctrl+N | Open a file / new Strata buffer |
| Ctrl+S / Ctrl+Shift+S | Save / Save as |
| Ctrl+F | Focus search |
| F3 / Shift+F3 | Next / previous match |
| Esc | Clear search and return to the editor |
| Ctrl+A, C, X, V | Select all, copy, cut, paste |
| Ctrl+Z / Ctrl+Y | Undo / redo |
| Tab / Enter | Insert the configured spaces / start a new line |
| Ctrl+R | Reload the current file |

Source and Markdown files accept UTF-8 up to 8 MiB. Source saves preserve an initial UTF-8 byte order mark. Enter follows the file's LF or CRLF convention. An unchanged source buffer follows disk updates. If the on-disk version differs from the saved baseline while you edit, use Save as to preserve your work separately. Replacing a dirty buffer or closing prompts you to save, discard or cancel. Saves stage and verify a temporary file in the destination folder before renaming it into place.

## Development

Built with Strata 1.8.5. The native UI uses kit.window.run with custom chrome, kit.ui.chrome, workbench, textfield, textarea and style. The editor uses kit.text for shaping, selection, clipboard, undo and colored spans. The CSS file supplies both window and syntax colors. The panorama is a local 1200 × 204 top-down BGRA bitmap. The shared Strata kits need no modifications.

See [the developer guide](DEVELOPMENT.md) for the module map, ownership rules and session format. The [local bug log](BUGS.md) lists fixes and regression tests.

Run the checks from this folder so tests can read the packaged theme and artwork. Close the app before replacing its executable.

```powershell
strata check
strata fmt src --check
strata lint src
strata test --both --no-cache
strata rails --memory --native --deny-findings --test
strata rails --audit
strata build
```

### Build and package

Use `strata build` or `strata build --debug` in this folder. The standard builds under `build/release` and `build/debug` use assets in the package root unless a stylesheet is present beside the executable. You can edit the project CSS and relaunch without recompiling.

For a portable release, run the included [PowerShell script](build.ps1).

```powershell
.\build.ps1
```

The script builds the program and copies the executable, theme, icon, banner and license to `build/portable/release`. Use `-DebugBuild` for `build/portable/debug`. Rebuilding refreshes that copy from the package root. Supply `-Compiler` with the path to `strata.exe` if necessary.

## License

Ridgeline is licensed under the [Apache License, Version 2.0](LICENSE). The package declares `Apache-2.0` in [strata.toml](strata.toml).
