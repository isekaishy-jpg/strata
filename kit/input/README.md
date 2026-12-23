# `kit.input`: actions, axes and bindings

Reference for Strata `v1.10.2`: what the kit holds and what it expects of its caller. For signatures and edge cases, read the modules in [this folder](.), or run `strata doc` on one (`strata doc kit/input/gamepad.str`).

High-level action/axis mapping, priority input context stacks, chords, input buffering, gamepad deadzones, Win32 XInput, interactive rebinding, and binding persistence — built cleanly above `kit.window`'s raw OS event stream.

## Modules

- `kit.input.gamepad`: Platform-independent `GamepadState`, button/axis constants, radial stick deadzone + response curve (`apply_radial_deadzone`), and trigger deadzone.
- `kit.input.router`: `Router` with priority `Context` stacks (`swallow_lower` + resume-tick suppression for keys/mouse/gamepad), `Binding` (multi-slot Primary/Secondary/Gamepad, modifier chords with chord shadowing, SOCD `SOCD_NEUTRAL`/`SOCD_LAST_WINS`), edge/tap/hold/double-tap/buffering (`pressed`, `released`, `tapped`, `hold_triggered`, `double_tapped`, `buffered`, `consume_buffer`, `axis2d`), `active_device` tracking, `on_focus_lost()`, interactive `begin_rebind` / `begin_rebind_slot(..., swap_on_conflict)` / `find_conflict`, `save_defaults` / `reset_to_defaults`, and named `Profile` save/load.
- `kit.input.labels`: Opt-in human-readable display labels (`key_label`, `source_label` → `"Ctrl+S"`, `"Space"`, `"LMB"`, `"GP A"`).
- `kit.input.window_adapter`: One-line `feed_window_event(&router, ev)` bridge from `kit.window.event.Event`.
- `kit.input.xinput`: Dynamic Win32 XInput loader (`xinput1_4.dll` / `xinput9_1_0.dll` via `std.dynlib`, zero link-time DLL requirement) with `poll(slot, &state)` and `set_rumble(slot, low, high)`.

## Verification

```powershell
.\target\release\strata.exe test kit\tests\input.str --both --no-cache
```
