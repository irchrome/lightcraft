# LightCraft UV (`uv`, 320–400 nm) — Status, Entry Gates, and Backlog

Branch: `uv` (branched from `ir` at `1ab9dc9e4`, local only).

## Scope & Status

**Backlog (`IR-25`, post-pilot).** No `IrEdition::Uv`, `LIGHTCRAFT_IR_FLAVOR=uv` runtime option, or UV workspace UI code has been added on this branch. Implementation starts only after the blocking tripod-matched RAW dataset and explicit owner sign-off.

## Planned Isolation Contract

| Parameter | Planned value |
|---|---|
| `LIGHTCRAFT_IR_FLAVOR` | `uv` |
| Library marker (`lightcraft-library.json`) | `{"schema": 1, "edition": "uv"}` |
| Settings & recent list | `editions/edition-uv/ui.json` |
| Desktop launch lock | Shared `~/.lightcraft-desktop.lock` (`exit 3`) |
| Selection lists / XMP | `library.{export,import}SelectionList` and `lcir:` XMP (`edition="uv"`) |

## Foundations Already on `ir` (`1ab9dc9e4`)

- **Pre-WB NIR-leak measurement module (`IR-22`):** `crates/pipeline/src/ir_leak.rs` and `develop.uvIrLeakMeasure` implement linear pre-WB subtraction (`C' = max(0, C_uv - alpha * scale * C_ir850)`) with strict input refusals (non-RAW/JPEG, `preview_only`, monochrome sensors, camera/dimension mismatch, missing exposure metadata, `scene_gradient_correlation < 0.55`).
- **Safety gates verified on 16-bit LinearRaw DNG pairs:** `useful_uv_signal_retained >= 0.70` measured strictly on the UV-carrying `B` channel, `zero_clipped_fraction_delta <= 0.05`, and `shadow_noise_growth_ratio <= 2.5`, forcing `recommendedEnabled = false` on over-subtraction.
- **Single-frame UV RAW checks (`IR-22`):** verified read-only refusal without a matched `~850 nm` pair across four full-spectrum UV RAW samples (channel ratios alone cannot separate NIR leak from Bayer UV response).
- **Verified UV filter provenance cards (`IR-16`):** clean-room reference records for UV bandpass/blocking glasses and stacks live in the color hub.

## Backlog (Entry Gates First)

1. **P0 — Tripod-Matched `UV + ~850 nm` RAW Dataset (Blocker):** capture at least 2 independent static scenes (calibration + held-out) with a matched UV stack and `~850 nm` IR reference on the same camera in manual mode, including an unclipped PTFE/grey diffuse target, sharp edges, and a deep shadow patch.
2. **P0 — Real-Pair Leak Calibration Audit:** run `develop.uvIrLeakMeasure` on the captured pairs and decide whether `v1` ships NIR-leak subtraction or diagnostics/warnings only.
3. **P0 — Go/No-Go Sign-off:** explicit owner approval to begin `edition-uv` implementation after steps 1–2.
4. **P1 — Edition Wiring (`uv`):** add `TestFlavor::Uv` / `IrEdition::Uv`, distinct icon/badge, `{"schema": 1, "edition": "uv"}`, `editions/edition-uv/ui.json`, isolation tests, and UIA accessibility coverage.
5. **P1 — UV Workspace v1:** PTFE/grey pre-mix WB (`sampledStage: "preMixSource"`), unrecoverable raw-clip warnings, NIR-leak calibration UI, clean-room UV false-colour palettes, and strict separation between reflected UV and UVIVF workflows.
6. **P2 — Linear Flat-Field Calibration:** compensate angular interference-filter shifts and vignetting in UV stacks.
7. **P2 — Physical Filter Curve Verification:** measure transmission curves for unmeasured owner filter stacks currently represented by reference proxies.
8. **P2 — UV Focus-Shift Culling Hint & Localization:** sharpness/focus-shift indicators during culling and locale translations for UV strings.
