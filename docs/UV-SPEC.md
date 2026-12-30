# LightCraft UV — Dedicated Ultraviolet Edition (`edition: "uv"`)

> **Status:** Active implementation (`irchrome/UV` branch) · **Roadmap link:** GitHub Project #1 `IR-25` (Decision B18), `IR-05`..`IR-09`, `IR-15`, `IR-17`, `IR-22`
> **Clean-room & licence:** Pure Rust (`MIT OR Apache-2.0`), zero third-party DCPs, LUTs, or GPL code.

---

## 1. Plain-Language Overview (What the Photographer Sees and Does)

**LightCraft UV** is a dedicated desktop edition (`LightCraft UV.app`, isolated settings and libraries) built on the same Rust core as LightCraft IR, stripped of IR-only panels (`Aerochrome`, `SuperBlue`, `IR-FALSE-COLOR`) and focused on ultraviolet photography (`320–400 nm`):

1. **White Balance That Keeps UV Clouds Alive (`UV-REFLECTED`):**
   - Pick a neutral target (**PTFE / Teflon**, grey stone, asphalt) using a rectangular/area sampler that automatically ignores clipped `R` pixels.
   - **Empirical finding from real UV RAWs (`GFX 50R`, `GFX50S II`, `Nikon Z f`):** reflected UV requires extreme negative tint (`ir_tint ≈ -72..-85`, boosting green ~3.5–4× relative to $\sqrt{RB}$). Uncompensated green boost pushes unclipped sky highlights +1.3..+1.8 EV past white (`20250825-DSC_4079.NEF`). LightCraft UV uses **Exposure-Safe UV WB normalization** (attenuating `R`/`B` instead of boosting `G` past `1.0`), preserving cloud texture immediately after picking white balance.
   - **Two-layer WB (`IR-08`):** wide base anchor (`±200`) + fine relative trim (`wb.uvTrimTemp` `±30`, `wb.uvTrimTint` `±15`) with **two independent resets** (`Reset Trim` keeps the PTFE anchor; `Reset WB Base` clears the anchor without touching exposure, tone, or palette).
2. **Temporary B&W Tone Check:**
   - One non-destructive toggle switches the Detail viewport to B&W luminance while adjusting Exposure, Highlights, Blacks, Dehaze (UV optical haze), and Clarity — without altering the photo's saved color settings or undo history.
3. **One-Click UV Palettes (with Strength & Preserve Luminance, `IR-17`):**
   - **Standard UV (`uvStandard`):** reproducible PTFE false-colour palette (blue / yellow / neutral grey).
   - **Swap Red ↔ Blue (`uvBGR` / `uvSoftBGR`):** turns UV skies cyan-blue and shifts cyan UV portrait skin back to natural warm tones.
   - **UV Mono (`uvMonoRed`, `uvMonoGreen`, `uvMonoLuma`):** sharpest UV-A monochrome from the Red channel (also removes green dichroic filter corner discoloration on wide lenses), deeper UV-A from Green, or Rec.709 Luminance.
4. **Single-Shot Bee / Bug Vision (`UV-BG / BEE`):**
   - Dedicated workflow for dual-band `UV + Blue + Green` filter stacks (`UG5 / Hoya U-330 / ZWB3 + S8612 / TSN575`): one-click toggle between **LMS Wavelength Order (`uvBgLms`, `-120°` rotation: `R(UV)→B, B→G, G→R` — spectral opposite of Aerochrome)** with `Preserve Luminance` on by default (preventing 6× perceived grain boost from `Blue→Green` transfer) and **No-Swap (`uvBgNoSwap`)**.
5. **UV-Induced Fluorescence (`UV-FLUORESCENCE`):**
   - Emission WB presets (`Daylight D65`, `High-K 12000 K`, `Barrier 2A 2600 K`) without PTFE, active ACES Reference Gamut Compression (`ir_gamut`) to protect narrowband neon chlorophyll/mineral emission, and quick access to spot/lint healing.

---

## 2. Pre-Demosaic UV Calibration (v2 — Implemented in `crates/raw/src/uv_predemosaic.rs`)

Available in the `UV-CALIBRATION` Edit section and via `develop.uvPreDemosaic`, running directly on linearized undemosaiced sensor data (`RawImage`) before demosaicing and colour conversion:
1. **Linear Flat-Field Calibration (`flatFieldPath`, `flatFieldStrength`, `flatColorOnly`):** builds a smooth, outlier-rejected per-CFA-phase 2D spatial model from a diffused PTFE flat-field RAW normalized to `1.0` at the frame centre, removing both optical vignetting and dichroic UV filter green/cyan corner shifts (`flatColorOnly = true` cancels only the chromatic corner cast while preserving natural lens vignetting).
2. **PDAF Horizontal Line Suppressor (`pdafStrength`):** per-CFA-phase robust 2nd-order vertical residual equalization across smooth columns, removing horizontal mirrorless PDAF banding exposed by `~3.5–4.0×` UV green gain without softening linear gradients or sharp horizontal edges.
3. **Linear Frame Subtraction (`subtractPath`, `subtractWeight`):** non-destructive linear float subtraction (`max(0, sci - weight * ref)`) of a matched-geometry Dark, UVIVF Ambient, or calibrated OOB-IR reference RAW.

- **Explicitly Out of Scope for `edition: "uv"`:**
  - Multi-frame `UV + VIS` / `Tri-Colour UV (315/345/380 nm)` stacking (deferred until matched pairs exist; aligns with `IR-20`).
  - Native CFA-stripped monochrome debayering (`MonoEqualized`), which belongs to the separate `True MONO` edition (`IR-11`).

---

## 3. Technical Appendix (Implementation Contract)

### 3.1. Edition Isolation (`IR-05` / B17)
- Flavor slug: `uv` (`LIGHTCRAFT_IR_FLAVOR=uv`, `--flavor uv`).
- Bundle ID & title: `art.irchrome.lightcraft-uv` · `LightCraft UV`.
- Isolated profile root:
  - macOS: `~/Library/Application Support/LightCraft UV`
  - Windows: `%APPDATA%\LightCraft UV`
  - Linux: `~/.local/share/lightcraft-uv`
- Top-bar visual identity: Ultraviolet stripe `#A855F7`, pill `#4C1D95` (WCAG contrast > 10:1 vs white), badge `◆ UV · EDITION` / `◆ UV`.

### 3.2. Exposure-Safe UV White Balance Math
Let `ir_temp_eff = clamp(ir_temp + uv_trim_temp, -200, 200)` and `ir_tint_eff = clamp(ir_tint + uv_trim_tint, -200, 200)` mapped through the log-gain curves in `crates/develop/src/ir_wb.rs` to sensor-space diagonal gains `(g_r, g_g, g_b)`:
- Standard IR mode (`uv_safe_highlights == false`): normalizes by Rec.2020 luminance `y_eff` (preserving existing IR baselines bit-exact).
- UV Exposure-Safe mode (`uv_safe_highlights == true`): normalizes by `max(g_r, g_g, g_b)` in sensor space (or `max(y_eff, max_channel_gain)`), guaranteeing no channel gain exceeds `1.0` so unclipped UV sky clouds never blow out on WB pick.

### 3.3. sRGB UV Palettes with Exact Luminance Preservation (`IR-17`)
For any white-preserving sRGB mix $S$ (rows sum to $1$) blended with strength $s \in [0, 1]$:
$$S_s = (1 - s) I + s S, \qquad M = P \cdot S_s \cdot P^{-1}$$
where $P$ is linear sRGB $\to$ linear Rec.2020. When `preserve_luminance` is enabled (with Rec.2020 luminance row $y^T = [0.2627, 0.6780, 0.0593]$):
$$M_{\text{lum}} = M + \mathbf{1} \cdot (y^T - y^T M)$$
This preserves both exact Rec.2020 luminance ($y^T M_{\text{lum}} = y^T$) and exact white neutrality ($M_{\text{lum}} \mathbf{1} = \mathbf{1}$) across both CPU and GPU (`finish.wgsl`) with zero shader divergence.

### 3.4. Engine Commands (`crates/engine/src/cmd/uv.rs`)
- `develop.uvWbPick` — `{x, y, size?}` or `{x0, y0, x1, y1}` marquee, `{safeHighlights?: true}`: rejects clipped pixels (`>= 0.98`), sets wide anchor (`ir_temp`, `ir_tint`), resets `uv_trim_*` to `0`, enables `uv_safe_highlights`.
- `develop.uvResetTrim` — resets only `uv_trim_temp` and `uv_trim_tint` to `0`.
- `develop.uvResetWbBase` — resets WB anchor + trim (`AsShot`, `uv_safe_highlights = false`) without changing exposure, tone, or palette.
- `develop.uvPalette` — `{palette, strength?, preserveLuminance?}`: applies `uvStandard | uvBGR | uvSoftBGR | uvBgLms | uvBgNoSwap | uvMonoRed | uvMonoGreen | uvMonoLuma`.
- `develop.uvFluorescencePreset` — `{preset: daylight | highK | barrier2A}`: sets emission WB and enables ACES gamut compression.
- `develop.uvPreDemosaic` — `{flatFieldPath?, flatFieldStrength?, flatColorOnly?, pdafStrength?, subtractPath?, subtractWeight?, reset?}`: configures v2 pre-demosaic linear RAW calibration (flat-field, PDAF suppressor, linear frame subtraction).
- UI commands: `section.uvReflected`, `section.uvBgBee`, `section.uvFluorescence`, `section.uvCalibration`, `view.uvTempBw`.
