# Ridgeline bugs

Keep application issues and their regression tests here. The Strata repository’s BUGS.md is for independently reproduced compiler and toolchain issues.

## Fixed in 6.1.0

- [x] **RL-7 · Internal identifiers appeared in the outline.** The source and document headings now read “STRATA SOURCE” and “OUTLINE”. The [sidebar](src/views/sidebar.str) also uses “1 open tab” for a single file. Check the headings by switching between Files and Outline on a source tab and a Markdown tab.

## Fixed in 6.0.1

- [x] **RL-3 · Reverse search skipped overlapping matches.** Searching for `ana` in `banana` found both hits going forward but Shift+F3 stayed at the second one. The [search regression](src/model/workspace.str) checks both directions.
- [x] **RL-4 · Reopening a completed section could hide remaining work.** If tasks changed while a project was closed, restoring the Open filter could show an empty section. [Session restore](src/app/projects.str) and live reload now use the same [filter reconciliation](src/model/tabs.str). Tests cover one completed section and completion of the entire roadmap.
- [x] **RL-5 · Duplicate tasks exchanged expansion state.** After expanding the second identical task and refreshing, the first one opened instead. [Live reload](src/model/workspace.str) now prefers the old row position, then the nearest matching row, as session restore does.
- [x] **RL-6 · Missing assets blocked startup.** A normal Strata build could open a CSS prompt and exit. Without the icon, native window creation could also fail. [Startup tests](src/main.str) cover the project layout, a local theme override, empty CSS and a standalone executable with no external assets. `files` in [strata.toml](strata.toml) puts the editable CSS and artwork beside the program.

## Fixed in 6.0.0

- [x] **RL-1 · Contextual keywords.** A layout declaration left `packed` uncolored and treated `align(16)` like a call. The same scanner missed `win64` and `com` after `extern`. The scanner now tracks declaration context and allows ordinary names such as `let packed = align(win64, com)`. See [the scanner tests](src/model/syntax.str) under “layout and ABI keywords depend on declaration context”.
- [x] **RL-2 · Signed exponents.** The scanner split `1e-8` and `2.5e+3` at the sign. It now consumes the exponent sign with its digits. The test “signed exponents stay whole while subtraction stays separate” also exercises `1-8`, `0x1e-8` and unfinished input in [syntax.str](src/model/syntax.str).
