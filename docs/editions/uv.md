# LightCraft UV (`uv`, 320–400 nm) — Status and Backlog

Branch: `uv` (edition leaf branch atop `ir`; root `edition.toml` pinned to `edition = "uv"`).

## Scope & Status

**UV v1 + v2 active (compile-time locked standalone edition).** `IrEdition::Uv`, `TestFlavor::Uv`, and the dedicated UV workspace sections (`UV-REFLECTED`, `UV-BG / BEE`, `UV-FLUORESCENCE`, `UV-CALIBRATION`) are integrated on the shared spine `ir` strictly guarded by `IrEdition::allows_uv()`, while this branch pins `edition = "uv"` in `edition.toml`. See [`docs/UV-SPEC.md`](../UV-SPEC.md) for full optical and pipeline specification.

## Edition Identity & Library Isolation

| Parameter | Value |
|---|---|
| `edition.toml` | `edition = "uv"` (compile-time locked; refuses foreign `LIGHTCRAFT_IR_FLAVOR`) |
| Standalone Windows binary | `LightCraft-UV.exe` (`ProductName = LightCraft UV`, violet `UV` icon/badge) |
| Updater & Linux app ID | `lightcraft-uv` / `art.irchrome.lightcraft-uv` |
| Library marker (`lightcraft-library.json`) | `{"schema": 1, "edition": "uv"}` |
| Settings & recent list | `editions/edition-uv/ui.json` |
| Desktop launch lock | Shared `~/.lightcraft-desktop.lock` (`exit 3`) |
| Selection lists / XMP | `library.{export,import}SelectionList` and `lcir:` XMP (`edition="uv"`) |

## Implemented Capabilities (UV v1 + v2 + `IR-22`)

- **Reflected UV (`UV-REFLECTED`):** exposure-safe max-gain PTFE WB (`develop.uvWbPick`, marquee + point sampling with >80% channel clipping warning), `IR-08` fine trim + dual reset (`develop.uvResetTrim`, `develop.uvResetWbBase`), non-destructive Temporary B&W Tone Check (`view.uvTempBw`), and non-stacking UV palettes (`Standard PTFE`, `R↔B (BGR)`, `Soft BGR`, `UV Mono Red/Green/Luma`).
- **Single-shot UV+Blue+Green (`UV-BG / BEE`):** `-120°` LMS wavelength rotation with `Preserve Luminance` toggle.
- **Fluorescence (`UV-FLUORESCENCE`):** UVIVF emission WB presets (without PTFE) and ACES neon gamut compression.
- **Pre-demosaic RAW Calibration (`UV-CALIBRATION`):** diffused PTFE linear flat-fielding, PDAF horizontal line suppression, and linear frame subtraction (`develop.uvPreDemosaic`) with validated absolute regular-file paths and cached calibration models (`crates/engine/src/files/uv_cache.rs`).
- **Pre-WB NIR-leak measurement module (`IR-22`):** `crates/pipeline/src/ir_leak.rs` and `develop.uvIrLeakMeasure` with strict safety gates on tripod-matched `UV + ~850 nm` pairs.

## Remaining Backlog

1. **P0 — Tripod-Matched `UV + ~850 nm` Field Dataset (`IR-22`):** capture at least 2 independent static scenes (calibration + held-out) with a matched UV stack and `~850 nm` IR reference on the same camera in manual mode to audit real-pair leak subtraction.
2. **P1 — Physical Filter Curve Verification & Field Flat-Field Validation:** measure transmission curves for unmeasured owner filter stacks and validate flat-field calibration on real dichroic UV captures.
3. **P1 — Release Qualification & Localization:** installers, shortcuts, file associations, macOS/Linux validation, and Russian/other locale entries for UV UI strings.
4. **P2 — UV Focus-Shift Culling Hint:** sharpness/focus-shift indicators during culling.
