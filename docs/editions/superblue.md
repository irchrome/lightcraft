# LightCraft SuperBlue (`superblue` branch / `super-blue` edition) — Status and Backlog

Branch: `superblue` (edition leaf branch atop `ir`; root `edition.toml` pinned to `edition = "super-blue"`).

## Edition Identity & Library Isolation

- Compile-time locked via root `edition.toml` (`edition = "super-blue"`): running `cargo build --release -p lightcraft` or `tools\package-windows-edition.ps1 -Edition auto` builds standalone `LightCraft-SuperBlue.exe` with cobalt `SB` icon/badge, PE `ProductName = LightCraft SuperBlue`, `UPDATE_APP.id = lightcraft-superblue`, and `art.irchrome.lightcraft-superblue` Linux app ID — zero runtime env vars required (conflicting `LIGHTCRAFT_IR_FLAVOR` values are refused).
- Alias `ir-blue` maps to `super-blue`.
- Library marker: `{"schema": 1, "edition": "super-blue"}`.
- Settings & recent list: `editions/edition-super-blue/ui.json`.
- Single-desktop lock: shared `~/.lightcraft-desktop.lock` (`exit 3` on concurrent launch).

## Current Status (Stages A–E Completed)

- **Edition isolation & guardrails (`IR-02`, `IR-05`, `IR-06`):** enforces own library ownership, separate UI preferences, exit code `3` on parallel launches, and blocks foreign `AEROCHROME` / `MONO` commands.
- **Dual-band sky bases & OkLab foliage:** 7 base matrices (`Snow Cobalt`, `Vivid Gold`, `Cobalt Gold`, `Vivid Orange`, `Autumn Amber`, `Coral Azure`, `Neutral Tame`) paired with a Cartesian OkLab foliage palette protecting cobalt/cyan sky hues (`>= 185 deg`) on both CPU and GPU.
- **Anchored fine WB `±20 / ±10` (`IR-08`, `IR-14`):** `0.1` step, proportional MIDI coarse `0.5` Tint step, and bit-exact `Clear Offset` return (`OKLab ΔE = 0.00000000`).
- **Confirmed-tag auto-apply gate & foreign-style cleanup (`IR-14`):** `develop.superBlueAuto` applies only when `superblue`, `irsuperblue`, or `bg3` tags are present with no conflicting filter tags and a colour sensor; UI surfaces `notice:irSbTagStatus`, `notice:irSbForeignStyle`, and `irSbClearForeignStyle`.
- **Foliage ratio mask audit (`IR-19`):** broadband channel-ratio heuristic is deliberately never labelled `NDVI` and remains hidden (`uiExposed = false`) because false-positive rates on skin are too high without spectral calibration (`13.3%` on a real portrait, `1.0` on synthetic skin).
- **Pre-WB clipping & selection lists (`IR-15`).**

## Backlog (Ordered by Priority)

1. **P0 — Sunny Sky, Clouds & Live Foliage RAW Set:** capture 3–5 unclipped sunny SuperBlue (and optional `BG3`) RAW frames combining cobalt sky, bright white clouds, live foliage/evergreens, and neutral stone (existing 3 test ORFs contain `0 px` of clouds and warm foliage).
2. **P1 — Cloud-Neutrality & `±20 / ±10` Calibration (`IR-14`):** validate OkLab foliage tuning and cloud neutrality on the new frames, plus `ExpoDisc` frames for native SuperBlue and `+ 720 nm`.
3. **P1 — Quick Culling `SuperBlue` Preview:** fast live preview look and culling bindings.
4. **P1 — Localization:** add locale entries for `IR-SUPERBLUE`, tag/foreign-style notices, fine WB controls, and channel-clipping diagnostics.
5. **P1 — Release Qualification (`IR-07`):** installers, shortcuts, file associations, macOS and Linux verification, and GPU-loss relaunch testing.
6. **P2 — Controller Profiles & Sky Gamut Widening (`IR-17`):** `X-Touch Mini V2` + `TourBox Elite` bindings and gamut-widening evaluation on SuperBlue skies.
7. **P2 — Calibrated Spectral Mask Revisit (`IR-19`):** keep hidden until sensor/filter calibration resolves skin false positives.
8. **P2 — Sensor Curve & Recipe Expansion:** acquire a verified camera QE curve for the primary SuperBlue body (currently unbundled in the hub) and expand verified dual-band recipes.
