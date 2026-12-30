# LightCraft IRChrome (`aerochrome` branch / `irchrome` edition) — Status and Backlog

Branch: `aerochrome` (edition leaf branch atop `ir`; root `edition.toml` pinned to `edition = "irchrome"`).

## Edition Identity & Library Isolation

- Compile-time locked via root `edition.toml` (`edition = "irchrome"`): running `cargo build --release -p lightcraft` or `tools\package-windows-edition.ps1 -Edition auto` builds standalone `LightCraft-IRChrome.exe` with coral `CHR` icon/badge, PE `ProductName = LightCraft IRChrome`, `UPDATE_APP.id = lightcraft-irchrome`, and `art.irchrome.lightcraft-irchrome` Linux app ID — zero runtime env vars required (conflicting `LIGHTCRAFT_IR_FLAVOR` values are refused).
- Aliases `aerochrome`, `ir-chrome`, `chrome` map to `irchrome`.
- Library marker: `{"schema": 1, "edition": "irchrome"}`.
- Settings & recent list: `editions/edition-irchrome/ui.json`.
- Single-desktop lock: shared `~/.lightcraft-desktop.lock` (`exit 3` on concurrent launch).

## Current Status (Stages A–E Completed)

- **Edition isolation & single-edition rollback (`IR-02`, `IR-05`, `IR-07`, `IR-12`):** isolated library ownership, separate preferences, exit code `3` on concurrent launch, and rehearsed update/rollback of `irchrome` alone with zero effect on `mono` (`OKLab ΔE = 0.00000000`).
- **Classic E-6 & 80A pipeline:** 9 clean-room linear base matrices (zero R↔B swap), 6 Look Presets (`True Crimson`, `Faded/Summer/Autumn Vintage`, `Deep Red & Cobalt`, `Nuclear Magenta`), skin-safe `E-6 Finish: Portrait`, film `Highlight Roll-off`, DCP-free `Filter Neutral WB` anchors, foliage/sky HSL, and primary calibration.
- **Anchored fine WB `±10 / ±5` (`IR-08`, `IR-10`):** log-uniform `0.1` step (`mean ΔE = 0.00008–0.00018`), proportional MIDI coarse steps (`0.5` Temp / `0.25` Tint), re-entry protection (`notice:irWbOutOfWindow`), `Set Current as Base`, and separate `Clear Offset` / `Reset Base`.
- **Zero-point magenta root cause (`IR-10`):** across `10/10` tested frames across 4 filter sets, `Anchor + base` is non-magenta (`10.88–33.92 deg`). The 4 frames that shift toward magenta at zero offset are moved solely by the `E-6 Finish` hue rotation (`-12` to `-15 deg`).
- **Minus-blue 3x3 matrix study (`IR-21`):** kept strictly research-only (`auto_enable = false`). Dual-band `IR Chrome` and `80A` stacks carry high blue leakage (`1.34` and `0.92`) and are excluded from minus-blue linear fitting.
- **Pre-WB clipping & `lcir:` XMP (`IR-15`, `IR-18`).**

## Backlog (Ordered by Priority)

1. **P0 — Paired Sun vs Shade Reference Shoot:** capture 2–4 matched sun/shade pairs on active cameras (`IR Chrome Lite`, `IR Chrome`, `80A`) covering portrait/skin tone, live foliage/evergreens, white clouds/grey card, and bright highlights.
2. **P1 — Recalibrate `E-6 Finish` Hue Rotation (`IR-10`):** address the `-12` to `-15 deg` shift toward magenta relative to `Anchor + base` without degrading cloud neutrality or skin tones; verify as an isolated change against `IR-01` baselines.
3. **P1 — Measure `IR Chrome Lite` Clip-In Curve (`IR-16`):** replace the standard `IR Chrome` proxy curve once measured transmission data is available.
4. **P1 — Quick Culling `Aerochrome` Preview:** fast live preview look and culling shortcuts.
5. **P1 — Localization:** add locale entries for `Set Current as Base`, `Clear Look Preset`, fine WB notices, and `lcir:` XMP labels.
6. **P1 — Release Qualification (`IR-07`):** installers, shortcuts, file associations, macOS and Linux verification, and live GPU-loss relaunch.
7. **P2 — Controller Profiles & Hub Reconciliation (`IR-04`):** `X-Touch Mini V2` + `TourBox Elite` bindings and owner decision on syncing `Chrome Lite` edits in `ir-profiles-hub`.
8. **P2 — Optional NIR-Leak Study, Colour Halation & Measured Camera QE (`IR-21`, `IR-22`):** evaluate only after measured camera QE curves and matched `850 nm` calibration frames exist.
