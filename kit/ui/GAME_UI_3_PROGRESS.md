# Game UI 3 — Progress Log

Supersedes the completion criteria in `kit/ui/GAME_UI_PROGRESS.md` (preserved as history).
All generated visual & benchmark artifacts live under `examples/out/game_ui_3/`.

## Baseline (captured 2026-12-13)
- Compiler: `strata 1.7.0`
- Workbench check: `OK: kit/ui/workbench.str passed typecheck and bottom-up visibility checks`
- Existing 19-suite runner (`tests/run_ui_vector_suites.ps1`): **143/143 tests passed in release** and **143/143 tests passed in `--debug`**, plus all 6 examples (`ui_panel`, `hud_label`, `vector_contact_sheet`, `ui_hud_fixture`, `ui_showcase`, `slug_preview`) OK.

## Stage Table

| Stage | Title | Status | Evidence / Paths | Measured Results | Blockers / Next Action |
|---|---|---|---|---|---|
| 1 | Minimal complete screen & runtime | **DONE** | `kit/ui/runtime.str`, `kit/ui/replay.str`, `examples/ui_runtime_min.str`, `examples/out/game_ui_3/runtime_min_frame{1,2}.png` | `cmds=8`, `text_quads=61`, `diff_pixels=20383` (visually verified) | — |
| 2 | One consistent measure, paint & hit-test tree | **DONE** | `kit/ui/draw.str` (`*_px`), `kit/ui/runtime.str`, `tests/ui_runtime.str` | 75%–225% DPI exact bounds; nested opacity probe `~64/255`; 0 reshapes/remeasures on hover | — |
| 3 | Live bindings, components & safe reload | **DONE** | `kit/ui/template.str`, `kit/ui/runtime.str`, `tests/ui_runtime.str` | `sync_data` in place; transactional reload + rollback; semantic snapshot | — |
| 4 | Input, focus, modal stack & host action contract | **DONE** | `kit/ui/runtime.str` (`ScreenStack`), `tests/ui_runtime.str` | `ui_runtime` 2/2 release & `--debug`; 0 gameplay leaks | Next: Stage 5 |
| 5 | Operable, skinnable controls & gallery | **DONE** | `kit/ui/controls_rt.str`, `examples/ui_control_gallery.str`, `tests/ui_controls_rt.str`, `examples/out/game_ui_3/control_gallery.png` | `ui_controls_rt` 3/3 release & `--debug`; gallery `cmds=50, text_quads=67` (visually verified) | Next: Stage 6 |
| 6 | App A — playable pause, settings & rebinding | **DONE** | `examples/app_settings.str`, `examples/out/game_ui_3/app_a_{hud,settings,confirm}.png` | 4 tabs, `[R]<->[E]` conflict swap, timeout revert + commit (`15 B`), `game_leaks=0` (visually verified) | Next: Stage 7-8 |
| 7 | Real virtualization with measured storage | **DONE** | `kit/ui/virtual.str`, `tests/ui_virtual.str` | `ui_virtual` 2/2 release & `--debug`; 100k records bounded to `<=16` live label slots; cycle trap verified | — |
| 8 | App B — inventory & transfer workflow | **DONE** | `examples/app_inventory.str`, `examples/out/game_ui_3/app_b_inventory_{before,after}.png` | 10k items, `live_slots=22`, rejected locked drop, split validation, `qty_conserved=30032` (visually verified) | Next: Stage 9-10 |
| 9 | App C — editor resource browser & inspector | **DONE** | `examples/app_editor.str`, `examples/out/game_ui_3/app_c_editor.png` | 20k resources, `flatten=158 us`, `visible=5016`, `live_slots=16`, coalesced scrub undo, workspace `9 B` (visually verified) | — |
| 10 | HUD, prompts, subtitles & localization | **DONE** | `kit/ui/l10n.str`, `examples/ui_gameplay_hud.str`, `examples/out/game_ui_3/hud_{normal,large_text}.png` | `dialogue_shapes=1`, 1.4x text scale @ 125% DPI, XML-escaped l10n, pseudo-locale (visually verified) | Next: Stage 11-12 |
| 11 | Hardening, differential tests & performance | **DONE** | `tests/ui_stress.str`, `examples/ui_bench_v3.str`, `examples/out/game_ui_3/bench_v3.txt` | 10k-op stress + diff + 100-cycle `live_bytes=0`; 1k HUD frames `1202 us` (`0` allocs); 100k realized rows `10866 us` (`max_live_slots=16`, `7781` painted, `736` recycles) | — |
| 12 | Consumer package, examples, runner & docs | **DONE** | `kit/ui/GAME_UI_RUNTIME.md`, `tests/run_game_ui_3.ps1`, `examples/ui_codex_fixture.str`, `examples/out/game_ui_3/codex_handoff_fixture.png` | **23/23 suites (152/152 tests release & `--debug`)**, 14 examples/apps, 13 verified artifacts | All 12 stages complete |
