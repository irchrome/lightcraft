# LightCraft MONO (`mono`) — Status and Backlog

Branch: `mono` (edition leaf branch atop `ir`; root `edition.toml` pinned to `edition = "mono"`).

## Edition Identity & Library Isolation

- Compile-time locked via root `edition.toml` (`edition = "mono"`): running `cargo build --release -p lightcraft` or `tools\package-windows-edition.ps1 -Edition auto` builds standalone `LightCraft-Mono.exe` with silver `MONO` icon/badge, PE `ProductName = LightCraft Mono`, `UPDATE_APP.id = lightcraft-mono`, and `art.irchrome.lightcraft-mono` Linux app ID — zero runtime env vars required (conflicting `LIGHTCRAFT_IR_FLAVOR` values are refused).
- Legacy alias `ir-mono` stays assigned to `MONO`.
- Library marker: `{"schema": 1, "edition": "mono"}`.
- Settings & recent list: `editions/edition-mono/ui.json`.
- Single-desktop lock: shared `~/.lightcraft-desktop.lock` (`exit 3` on concurrent launch).

## Current Status (Stages A–E Completed)

- **Edition isolation & switching (`IR-02`, `IR-05`, `IR-06`, `IR-12`):** refuses foreign and untagged libraries before locking; switches cleanly from `irchrome` to `mono` in under 2 seconds in Windows pilot benchmarks.
- **3-class sensor audit & double-EQ guard (`IR-11`):** `debayer.inspect` classifies `nativeMono`, `convertedCfaMono`, and `colorCfa` (`bwirRecommended = true`); `MonoDiagnostics::already_equalized` skips 2x2 equalization on native mono or already-flat planes.
- **Strict achromatic output (`IR-11`):** `FinishParams::mono_source` locks monochrome renders to exact grey — `28/28` real RAW exports verified `nonGray = 0` and `maxChannelDiff = 0`, removing 1-LSB chroma speckle. On converted CFA monochrome bodies, `Adaptive` 2x2 phase equalization sharply reduces corner maze artifacts (`9.27–12.83%` down to `0.44–3.66%`).
- **Focused monochrome UI (`IR-11`):** hides colour-only controls (`B&W`, `Auto Fix`, `Profile`, `Color`, `Calibration`, `nrColor*`, `removeCA`, `defringe`, RGB curve channels) while preserving `Tone`, micro-contrast, sharpening/NR, `Grain`, `Clipping (J)`, `edit:monoSensorBadge`, 29 film presets, and 6 print toners.
- **3-shot monochrome trichromy (`IR-20`):** `crates/merge/src/trichrome.rs` and `merge.irTrichrome` (restricted to `ir` and `mono`) decode RAW inputs with `develop_mono`, align via MOPS with `zncc_translation` fallback, detect motion with collinear log-gradients, and export full-overlap 16-bit TIFF or LinearRaw DNG. Real-world test triplets with strong object movement are honestly refused (`motionFraction >= 0.35`).
- **Pre-WB clipping (`IR-15`):** reports `measuredOn = "monoSensor"` for monochrome RAW files.

## Backlog (Ordered by Priority)

1. **P1 — Field Calibration RAWs:**
   - capture 1–2 static tripod 3-filter triplets (`IR + R + G` and/or `R + G + B`) with zero subject/wind motion to validate `merge.irTrichrome` end to end;
   - capture 1–2 unclipped uniform flat-field frames and 1–2 fine high-contrast texture frames with dark corners.
2. **P1 — Tune 8-Neighbour `hot/dead` Thresholds (`IR-11`):** reduce false-positive pixel replacements on dense textures and clamped phase gains.
3. **P1 — Localization:** add Russian and other locale entries for new monochrome badges, sensor warnings, and phase-EQ / clipping labels.
4. **P1 — Release Qualification (`IR-07`):** installers, shortcuts, file associations, macOS and Linux validation, and live GPU-loss relaunch.
5. **P2 — Linear Flat-Field Calibration:** sensor non-uniformity and optical dust correction for converted monochrome and `720/850 nm` setups.
6. **P2 — GUI Dialog for `IR Trichrome Stack`:** overlap preview, explicit channel ordering, and clear motion-refusal feedback atop `merge.irTrichrome`.
7. **P2 — Native 1-Channel Non-Bayer RAW Samples:** obtain licensed sample RAWs (`cpp == 1, cfa == None`) before claiming support for dedicated monochrome bodies.
8. **P2 — Controller Profiles & `mono-ir` Presets:** `X-Touch Mini V2` + `TourBox Elite` bindings and expanded monochrome film looks.
