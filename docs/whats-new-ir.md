# What's new in LightCraft IR

## Unreleased

- **Per-edition spectral workspaces and hidden-edit protection (`IR-06`):** `mono`, `irchrome`, `bwir-color`, `super-blue`, and `ir` enforce one shared capability matrix across `Edit` sections, tool strip, menus, `section.*` commands, keyword auto-open, MIDI modes, CLI/MCP commands, Copy/Paste, Auto Sync, and presets. Photos opened with edits from hidden or conflicting modes keep their rendering untouched and show an accessible notice banner (`notice:irHiddenAdjustments`) with one-click reset/clear actions.
- **Orthogonal 4-action reset contract (`IR-06`):** `Reset WB & Mix` (`develop.irReset`) now resets only White Balance (to As Shot, clearing wide IR WB and anchor), Channel Mixer, active IR mix, SuperBlue foliage, and Chrome E-6 finish/roll-off — preserving manual Contrast, Exposure, Vibrance, Saturation, Curves, Grain, Mono, Debayer, and Look Presets. Explicit `Clear Style` / `Clear Film Look` (`develop.irClearStyle`) removes curated `AEROCHROME` styles or `MONO` film looks using recorded style provenance (`DevelopSettings::ir_style`). Copy/Paste and Auto Sync now replace `ir_mix`, `ir_style`, and `wb.ir_anchor` atomically (fixing stale `ir_mix` and `foliage` leaks across modes).
- **Anchored log-gain Fine IR WB and dual resets (`IR-08`):** wide `±200` IR white balance remains bit-identical at zero offset (`OKLab ΔE = 0.0000`) while adding optional `wb.ir_anchor` and uniform log-gain Fine WB scale presets (`Fine ±10/±5` and `Fine ±5/±2.5` for `AEROCHROME`, `Fine ±20/±10` for `IR-SUPERBLUE`, `Fine ±40/±20` for `IR-FALSE-COLOR`, plus `Full ±200`) with `±200` headroom warnings (`notice:irWbLimit`), unclipped extreme legacy anchors, and separate `Clear Offset` (`develop.irWbClearOffset`) and `Reset Base` (`develop.irWbResetBase`) actions aligned across UI, keyboard (`wb.irFineTemp`/`wb.irFineTint`), MIDI, and CLI/MCP.
- **Non-invasive build fingerprints and single-edition rollback (`IR-07`):** `app.irVersion` and `library.info["irBuild"]` report fork version, edition, `ProcessVersion::LATEST`, `IR_RENDER_CACHE_EPOCH`, `irMixCatalogCount`, and `nikonHe` without bumping upstream cache, look, catalog, or process versions; `develop.get` reports `futureProcess: true` for future process versions.
- **Fine IR WB re-entry guard, base re-anchoring, and proportional MIDI Tint (`IR-10`):** opening a photo whose offset exceeds its fine window now selects `Full ±200` (disabling narrower fine pills with live `notice:irWbOutOfWindow` instead of clamping or jumping), adds `"Set Current as Base"` (`develop.irWbTrim {"setAnchor": true}`), and matches coarse MIDI Tint steps to the fine window (`0.5 / 0.25` in `IrChrome`, `1.0 / 0.5` in `IrSuperBlue`, `0.1` in `Fine`).
- **Pure-monochrome sensor neutrality, double-equalization guard, and focused UI (`IR-11`):** `FinishParams::mono_source` locks pure monochrome exports strictly to `R == G == B` (eliminating 1-LSB LUT/matrix speckles while keeping explicit `MonoToner`), `MonoDiagnostics::already_equalized` skips redundant 2×2 phase equalization on native 1-channel or already-flat planes, `debayer.inspect` reports headless `sensorClass`/`bwirRecommended`, and `Edit`/`Debayer` hide colour-only controls on pure monochrome sources while keeping Tone, Microcontrast, Detail, inline `Grain`, and `Clipping (J)`.

- Each native edition now has a separate default library and recent list. Within one edition, create and switch between as many series libraries as you like; opening another edition's library tells you which edition owns it. Keep the whole library folder together when moving or backing it up. Existing untagged libraries stay with their original editor.

- The desktop pilot allows one LightCraft editor at a time per user. Close the current editor before opening another edition. For the original desktop, use the Stable fork's `--launch-original` shortcut described in the README. A directly launched older binary cannot enforce the rule.

## LightCraft IR 0.24.0-ir.1-beta.2

### IR Highlight Continuity, GFX 50 Spectral Matrices & Aerochrome v0.24 Recalibration
- **Rim-continuous IR highlight reconstruction without neighbour bleed:** refines clipped RAW highlight recovery (`crates/engine/src/files/load.rs`, `crates/raw/src/highlight.rs`) to preserve local rim continuity across 1–2 channel clipped water/sky transitions without bleeding surrounding foliage hues into clipped highlights, and adds fork-scoped cache invalidation (`IR_RENDER_CACHE_EPOCH` + `SOURCE_VERSION = 3`) so existing `beta.1` previews rebuild cleanly.
- **WB-extremity-scaled & cast-gated `HighlightClipMap` (CPU + GPU):** feathers the highlight clip mask and gates `HighlightClipMap` on pre-WB highlight colour cast and WB shift extremity so bright neutral highlights stay clean under extreme IR white balance without washing out naturally coloured midtones or skies.
- **Fujifilm GFX 50S / 50R / 50S II spectral matrices & B&W JPEG curve fix:** adds measured GFX 50 series spectral camera matrices (`crates/raw/src/spectral.rs`) and IR Chrome anchors, and stops B&W embedded JPEGs from imposing monochrome tone curves onto colour RAW camera-preview fits.
- **Aerochrome Look Presets & Classic E-6 updates for `v0.24`:** recalibrates Aerochrome Look Presets for the `v0.24` pipeline, refines the Classic E-6 chroma gate, strengthens `IR Chrome Lite`, and updates `develop.irReset` to also clear `Vibrance`, `Saturation`, and active Look Presets in one Undo step.

## LightCraft IR 0.24.0-ir.1-beta.1

### Per-Mask Local IR Channel Mixing & Pre-IR AI Segmentation Cache
- **Per-mask local IR channel permutations (`IR Channel Mix` in Masks):** adds independent local sRGB channel mixing per mask (`Inherit`, `Base` returning to the pre-IR base mixer while keeping WB and manual Channel Mixer edits, `Swap R↔B`, `Swap R↔G`, `Swap G↔B`, `Rotate R→G→B`, `Rotate R→B→G`) with `Strength` (`0–100%`), linear Rec.2020 `Preserve Luminance`, smooth local `ir_gamut` coverage blending, full CPU/GPU equivalence, `mask.adjust` automation, `MaskEffect` preset grouping, and live hover + keyboard-focus preview.
- **Stable AI segmentation across global IR swaps & multi-object masks:** normalizes `Session::segment_key` to the pre-IR base mixer when a global IR swap is active (so switching global IR mixes neither invalidates cached `SAM 2.1` / `EoMT` / `BEN2` embeddings nor feeds monochrome/false-colour channels into RGB-trained segmenters), preserves active local IR swaps when adding second/subsequent `Object` components on GPU, and guides explicit `SAM 2.1` detail passes with coarse bounding boxes while guarding against area collapse.

### Rebased on upstream LightCraft v0.24.0
- **Masking & local editing:** grouped mask adjustment sections (`Light`, `Color`, `Effects`, `Detail`), per-mask `AlphaCache` on CPU and GPU, GPU-accelerated `Heal`/`Fill` (`SpotMode::Fill`), transactional AI mask pasting (`Session::paste_settings`), rectangle drag selection for `Color Range` masks, and `Delete All Masks`.
- **Colour, grading & scopes:** `Global` wheel in `Color Grading`, live `Color Mixer` band range preview, live `White Balance Selector` preview, `KelvinScale` options (`Lightroom`, `Logarithmic`, `Mired`) extended cleanly down to the fork's `1300 K` IR floor, camera-restricted creative profiles (`crs:CameraModelRestriction`), and movable `Vectorscope` and `Waveform` scopes.
- **Library, metadata & localization:** system-language startup and `Language: Sync with System`, exposure compensation preserved in rendered exports, `Locate Missing File` metadata backfill for unread Lightroom catalog records, virtual-copy deduplication in Assisted Culling, and clean shared-sidecar moves on import.

## LightCraft IR 0.23.0-ir.1-beta.3

### Full `wgpu` GPU Acceleration for Open AI Masks, X-Touch Mini Mode-Aware V2 & Keyword Routing
- **Full `BEN2` & `EoMT` neural inference on `wgpu` (`Metal` / `Vulkan` / `DX12`):** runs both `BEN2` foreground matting (Swin backbone + high-res decoder head) and `EoMT` panoptic semantic segmentation (`Subject` / `Sky` / `Background`) natively on cross-platform `wgpu` compute shaders across macOS, Windows, and Linux.
- **GPU pipeline & UI responsiveness improvements:** moves the tile noise model (`nrcj.wgsl`) and `HighlightClipMap` white-balance blending (`map.wgsl`) onto the GPU, accelerates AI mask guided filtering, and defers inactive IR panel work during slider drags.
- **Behringer X-Touch Mini Mode-Aware V2 & Windows WinMM fix:** upgrades `ir-controller` to a 5-mode × 7-group IR workflow (`IR-FALSE-COLOR`, `IR-MONO`, `MONO / DEBAYER`, `AEROCHROME`, `IR-SUPERBLUE`) with muscle-memory anchors (`Light + Smart WB`, `Tone Curve`, `Texture & Detail`, `Masks` with Subject/Sky/Background/Object creation + local adjustments, `Before/After`), hardware-icon bottom row (`Undo`, `Redo`, `Prev`, `Next`, `Mode ↻` with `Hold + Top 1..5` direct jump and fullscreen-safe section opening, `Reject`, `Pick`, `WB Picker`), `Layer A` (`Fine 0.25×`), `Layer B` (`Grid → Detail → Fullscreen`), 60 mm fader zoom (`Fit → 400%`), and independent input/output port health tracking on Windows WinMM.
- **Keyword-driven IR Edit sections (`Settings ▸ IR Keywords`):** selecting a photo tagged with filter keywords (`590nm`, `aerochrome`, `superblue`, `irmono`, `debayer`, or custom user aliases) automatically opens the corresponding IR workspace in `Edit`.

## LightCraft IR 0.23.0-ir.1-beta.2

### Aerochrome Look Presets, Portrait Skin Protection & Wide IR WB Stability
- **6 Curated Aerochrome Look Presets (`develop.irChromeStyle`):** adds `True Crimson`, `Faded Vintage`, `Summer Vintage`, `Autumn Vintage`, `Deep Red & Cobalt`, and `Nuclear Magenta` in `AEROCHROME` with an `Amount` slider (`0–150%`), live hover preview, and automatic `E-6 Finish → Matrix` handoff (preserving custom user `PointColor` entries) so foliage hue shifts never double-stack into magenta casts.
- **Skin-tone protection in `E-6 Finish: Portrait` & Look Presets:** re-gates `PORTRAIT_SAFE_PTS` (`chroma = 0.175`, `range = 50`, `lum_range = 60`, `hue_shift = -44`) for strictly zero shift across skin midtones and facial shadows (`C <= 0.095`) while rotating sunlit foliage cleanly; rebalances `True Crimson` and `Summer Vintage` to keep skin shadows warm (`G > B`) with cleaner shadow grain; adds clear accent borders to active `E-6 Finish` and `Highlight Roll-off` chips.
- **Wide IR WB pole/sign-flip fix & `HighlightClipMap` guard:** replaces signed `y` normalization in `ir_wb_matrix_for` with `max(y, 0.5 * y_pos)` (`y_pos = luma(max(M·D·M⁻¹·1, 0))`, fallback `y_d > 0`), eliminating the `y <= 0` singularity and image inversion on negative-luma camera matrices (CPU, GPU `wb_k`, `mixerNeutralPick`, and auto tone) while remaining bit-identical on healthy in-gamut renders; clamps `HighlightClipMap` luma to `L·max(c, 0)` so clipped highlights never black out.
- **Smoother `wb.irTemp` / `wb.irTint` slider response (`sinh` track scale):** remaps wide IR WB slider tracks in `ControlSpec` and `SliderField` via closed-form `sinh` (`k_temp = 3.4312`, `k_tint = 3.9353`), giving `+45–62%` more drag travel in the creative `±40` zone with zero render change for existing catalogs and presets.

## LightCraft IR 0.23.0-ir.1-beta.1

### AI Masking Fixes, GPU AI Mask Rendering & M4 Speedups
- **Automatic AI mask recompute on Copy / Paste / Sync / Preset apply:** pasting or syncing `Subject`, `Sky`, `Background`, or `Describe` masks onto another photo now clears the source photo's baked segmentation raster and automatically recomputes each semantic AI mask for the target photo (including background batch sync for non-active photos), while keeping all local adjustments, edge, refine, invert, and mask names intact. Added a manual **`Update AI Mask`** context-menu action (`mask.recompute`).
- **GPU-accelerated AI mask evaluation (`eval_seg_gpu`):** `Prompt` and `Object` masks now evaluate their bilinear logit sampling, edge-aware guided filter, sigmoid, and feathering directly on the GPU (`mask.wgsl` / `map.wgsl`) instead of stalling the pipeline for a GPU→CPU `log_l` readback and CPU guided filter on every render.
- **UI & BEN2 performance improvements:** caches AI mask pin centroids (`seg_center`) instead of decompressing 512×512 `SegMask` blobs on every UI frame, replaces `base64_decode`'s linear scan with an O(1) lookup table, precomputes BEN2 Swin attention masks / relative position biases / sine position grids at load time, and releases BEN2's 512 MB `shallow` feature map immediately after downsampling.
- **Masking Overlay Opacity fix:** keeps the `Opacity` slider enabled whenever the colored mask overlay is actually shown (including Auto overlay mode on newly created masks and `Show all overlays`), while still disabling it when the overlay is explicitly hidden (`O`).
- **IR / Aerochrome Reset fix (`develop.irReset`):** the `Reset` button in `AEROCHROME`, `IR-FALSE-COLOR`, `IR-MONO`, and `IR-SUPERBLUE` now resets White Balance back to `As Shot` (clearing wide `irTemp`/`irTint`) together with `Channel Mixer`, active IR mix, and Chrome E-6 finish (`point_colors`) / highlight roll-off curves in one Undo step.

### Rebased on upstream LightCraft v0.23.0 & Linux Packaging
- **Full upstream LightCraft v0.23.0 base:** incorporates upstream's Craft UI panels, context menus,
  keyboard/accessibility improvements, upstream `ChannelMixer` integration (PR #3579 merged upstream),
  and v0.23.0 catalog and pipeline updates with 100% functional parity to LightCraft IR 0.22.0-ir.1-beta.6.
- **Cached evaluated masks (`StageCache` / `GpuStages`):** skips redundant mask re-evaluation and GPU readbacks during slider drags.
- **Linux `.deb` and `.rpm` packaging (`nfpm`):** adds pure-Rust Debian/Ubuntu `.deb` and Fedora/RHEL/openSUSE `.rpm` packages alongside macOS Apple Silicon DMG and Windows x64 portable ZIP.

## LightCraft IR 0.22.0-ir (Beta)

### Native MIDI Controller, Wide DCP-Free IR Chrome WB & Legacy DCP Opt-In (beta.6)
- **Native MIDI hardware controller support (`Behringer X-Touch Mini`):** class-compliant USB MIDI via `midir` (CoreMIDI on macOS, WinMM on Windows) with hot-plug auto-connect, 16-channel Mackie Control (MC) auto-switch + Standard-mode warning toast, bidirectional LED ring & button feedback, push-to-reset encoders, Fine precision mode (`Layer A`), single-step Undo grouping, 60 mm fader zoom, and optional `xtouch-mini.json` override. Ships with the IR-first V1 layout: 4 encoder banks (`Light & IR WB` with swap-projected `IR Temp/Tint`, `Effects, Color & Film` with `Texture / Clarity / Dehaze / Vibrance / Saturation / Vignette / Halation / Straighten`, `IR Channel Mixer`, `Aerochrome HSL`) plus `Crop`, `Show Original`, `Masking` (auto-routing Banks 1–2 to the active mask's local adjustments), and toggleable `WB Picker`.
- **Wide DCP-free IR Chrome WB beyond `2000 K` & `Classic E-6 — Deep Crimson`:** extends `Filter Neutral WB` (`develop.irChromeNeutral`) onto built-in `Color` + wide `wb.irTemp` / `wb.irTint` beyond the `2000 K` Kelvin floor, adds the high-separation `Classic E-6 — Deep Crimson` linear matrix with exact neutrals, and guards extreme-WB IR RAWs against degenerate JPEG look-matrix overfitting so spectral camera matrices keep Temp and Tint clean and orthogonal.
- **Opt-in legacy DCP selection (`Enable DCP selection (legacy)`):** hides legacy Adobe-workaround `Infrared Temp` `.dcp` profiles by default across IR Edit sections, the Profile menu, and the Profiles browser while keeping `Color` + wide `wb.irTemp`/`wb.irTint` as the primary path and preserving any already-active DCP on existing photos.

### QA Fixes, Highlight Protection & DNG / IR WB Polish (beta.5)
- **Clean sky highlights under IR & strong WB shifts (`HighlightClipMap` & `sensor_basis` guard):** excludes overfitted per-file JPEG look matrices (`cond > 8.0` or `det <= 0`) from sensor-space `M·D·M⁻¹` IR WB conjugation and tracks sensor-rebuilt neutral highlights (`CLIPPED_*` + `FROM_CLIPPED_*`) via `HighlightClipMap` so post-decode IR and Kelvin WB shifts keep clipped sky highlights neutral (CPU + GPU parity) without desaturating unclipped foliage.
- **Deferred DNG profile look tables & decoupled IR WB:** defers embedded DNG `ProfileHueSatMap` and `ProfileLookTable` past white balance (fixing unrecoverable blue casts on 590 nm / IR DNGs) and decouples wide `wb.irTemp` / `wb.irTint` from stale or clamped Kelvin `Temp`/`Tint`.
- **Channel-permutation-aware IR WB, neutral mixes & SuperBlue / Chrome / BEN2 QA fixes:** projects perceptual Blue↔Yellow / Green↔Magenta sliders across all 6 RGB channel permutations (`SwapGB`, `SwapRG`, `RotateRGB`, `RotateRBG`, `SwapRB`), preserves SuperBlue base and foliage during `mixerNeutralPick`, syncs 62 neutral-preserving clean-room mixes from `ir-profiles-hub`, routes `Filter Neutral WB` (`develop.irChromeNeutral`) to wide `wb.irTemp`/`wb.irTint` on built-in `Color` (and Kelvin on DCPs), tightens SuperBlue cyan/sky hue protection (`>= 185°`), adds BEN2 degenerate landscape-mask fallback (`is_degenerate_scene_mask`), and refines tooltips across IR, Debayer, and Masking panels.

### Rebased on upstream LightCraft v0.22.0
- **Optics ▸ AI Defringe:** optional model-driven colour-fringe removal (configure a user-supplied model in Settings ▸ AI Defringe).
- **WB-balanced RAW demosaicing:** removes thin yellow/green/cyan/magenta outlines along high-contrast branches, foliage, and highlights against bright skies.
- **Process V13/V14 & colour fidelity:** log-space Heal without rings on sky gradients, refined Shadows / Texture / Global wheel response, Film Grain V7, Colour NR V6, and preserved negative channels for extreme matrices.
- **UI & workflow polish:** `Shift+Tab` hides and restores all panels, `Space` opens Detail from Grid, Crop displays pixel dimensions while dragging, Export uses dropdowns and Lanczos-3 downscaling, SAM 3 runs on GPU, and GPU surface reconfiguration errors no longer fall back to CPU.

### Unified IR, SuperBlue, IR Chrome, Monochrome & Open AI Masking (beta.4)
- **Dedicated `Edit` sections:** `MONO / DEBAYER`, `IR-FALSE-COLOR`, `IR-MONO`, `AEROCHROME`, and `IR-SUPERBLUE` live directly at the top of `Edit`.
- **SuperBlue IR looks (`IR-SUPERBLUE`):** 7 dual-band sky base matrices plus a native Cartesian OkLab foliage palette (`Base`, `Yellow`, `Orange`, `Red`, `Pink`) that preserves cobalt skies, snow, clouds, and neutral stone without edge fringing.
- **IR Chrome & 80A looks (`AEROCHROME`):** clean-room Classic E-6 (`Standard`, `Lite`, `Compatible`, `Portrait`, balanced/high-red bands) and 80A matrices (no R↔B swap), OkLCh finishes, highlight roll-off curve, and measured filter-neutral WB (`Filter Neutral WB`).
- **Monochrome RAW Debayer & 29 Film Looks (`MONO / DEBAYER` & `Debayer` panel):** `MonoRaw`, `MonoEqualized` (Global & 2D polynomial + `r⁴` Adaptive with local residual), `MonoSuperpixel`, single-channel extraction, 8-neighbor hot/dead pixel suppression, 29 clean-room monochrome film presets (H&D curve, 7 base curves, edge-preserving NR, halation, 6 print toners), and Adams Zone histogram ticks.
- **Open AI Masking (`SAM 2.1`, `BEN2`, `EoMT`, `OWLv2`):** permissive Apache-2.0 / MIT local segmentation, background matting, semantic Subject/Sky/Background, and open-vocabulary text masks alongside SAM 3 (`tools/install-open-masks.sh`).
- **Wide DCP-free IR White Balance & `1300 K` Kelvin floor:** singularity-free `wb.irTemp` / `wb.irTint` (`±200`) on RAW files using built-in `Color`, `1300 K` lower Kelvin floor and post-WB `HueSatMap`/`LookTable` application for `.dcp` profiles, and Kelvin rebalancing for Fujifilm `GFX50S II` `.RAF` and matrix-bearing `.dcp` profiles.
- **62 clean-room sRGB infrared mixes** with live hover preview, `ir_gamut` soft highlight compression (CPU + GPU), camera-bound `.dcp` filtering, automatic NEF `nikon-he` re-probe, and single-step Undo swap reset on profile switch.

## LightCraft IR 0.21.1-ir

### Dedicated Infrared sections in Edit
- Edit now groups IR workflows into dedicated IR-FALSE-COLOR (camera-bound IR DCP profile selector, WB & neutral pickers, 46 sRGB false-color mixes, vibrance/saturation), IR-MONO (infrared monochrome mixes + tone & contrast), and AEROCHROME (Chrome/Aerochrome DCPs, Foliage & Sky HSL, Primary Calibration).

### Automatic channel swap reset on profile switch
- Choosing a different camera profile automatically clears any active Channel Mixer IR swap or neutral-point pick calibrated for the previous profile, recorded in one Undo step.

### Extended sRGB IR mix catalog & hover preview
- Includes 46 clean-room sRGB infrared channel mixes with family filters, live hover preview across Edit and Infrared tabs, ir_gamut spectral highlight compression, and CPU/GPU parity.

### Camera-bound DCP profiles & RAW decoders
- Camera DCP profiles are filtered to each photo's camera model (UniqueCameraModel) and copied or pasted safely across different cameras.
- Includes measured compressed 12-bit Olympus E-M1 Mark II ORF decoding (ir_olympus12) and optional Nikon High Efficiency NEF decoding (--features nikon-he).

### Rebased on upstream LightCraft v0.21.1
- Rebuilt atop upstream LightCraft v0.21.1 with a distinct infrared praying mantis app icon and clearer Library upgraded catalog migration notices.
