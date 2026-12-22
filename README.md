# LightCraft IR

An infrared photography fork of [storytold/lightcraft](https://github.com/storytold/lightcraft) — the open-source, pure-Rust photo library and non-destructive raw developer, rebased on upstream `v0.23.0`.

- **Author:** [Alexandr Korolev](https://cv.irchrome.art/)
- **Website:** [https://irchrome.art](https://irchrome.art)
- **Telegram:** [https://t.me/revvoensovet](https://t.me/revvoensovet)
- **2027 Roadmap:** [`docs/roadmap-ir-2027.md`](docs/roadmap-ir-2027.md)
- **Upstream:** [https://github.com/storytold/lightcraft](https://github.com/storytold/lightcraft)

![LightCraft IR — IR-FALSE-COLOR workflow](docs/images/ir-false-color-showcase.jpg)

## Download (macOS, Windows & Linux)

Two beta tracks are currently available on [GitHub Releases](https://github.com/irchrome/lightcraft/releases) — **0.23 Beta** (recommended, rebased on upstream `v0.23.0`) and **0.22 Beta** (previous `v0.22.0` baseline kept available during the transition):

| Release | Upstream base | Platforms | Link |
|---|---|---|---|
| **0.23.0-ir.1-beta.2** *(recommended)* | `v0.23.0` | macOS (`aarch64` DMG), Windows (`x64` portable ZIP), Linux (`x86_64` `.deb` / `.rpm`) | [Download v0.23.0-ir.1-beta.2](https://github.com/irchrome/lightcraft/releases/tag/v0.23.0-ir.1-beta.2) |
| **0.22.0-ir.1-beta.6** *(previous beta)* | `v0.22.0` | macOS (`aarch64` DMG), Windows (`x64` portable ZIP) | [Download v0.22.0-ir.1-beta.6](https://github.com/irchrome/lightcraft/releases/tag/v0.22.0-ir.1-beta.6) |

### Differences between 0.23 Beta and 0.22 Beta

| Area | `0.22.0-ir.1-beta.6` | `0.23.0-ir.1-beta.2` |
|---|---|---|
| **Aerochrome Look Presets & Skin Protection** | Base matrices + `E-6 Finish` only | Adds 6 curated Look Presets (`True Crimson`, `Faded Vintage`, `Summer Vintage`, `Autumn Vintage`, `Deep Red & Cobalt`, `Nuclear Magenta`) with `Amount` & hover preview, skin-safe `E-6 Finish: Portrait`, non-stacking finish handoff, and accent-highlighted finish chips |
| **Wide IR WB Stability & Slider Feel** | Quadratic track; pole/sign-flip on extreme blue shifts with negative-luma camera matrices | Pole-free `max(y, 0.5·y_pos)` normalization (CPU + GPU) + non-negative `HighlightClipMap` luma + `sinh` track decrowding (`+45–62%` travel in `±40`) with zero render drift |
| **Upstream base & UI** | Upstream `v0.22.0` (custom fork `ChannelMixer` patch stack) | Upstream `v0.23.0` with merged upstream `ChannelMixer` (PR #3579), Craft UI panels/menus, and v0.23.0 catalog & accessibility updates |
| **AI Mask Copy / Paste / Sync** | Copies source photo's baked segmentation raster verbatim | Automatically strips source rasters and recomputes `Subject` / `Sky` / `Background` / `Describe` masks for each target photo + adds **`Update AI Mask`** (`mask.recompute`) |
| **AI Mask & Masking Speed** | CPU readback + CPU guided filter on every render; pin centroid decoded every UI frame | Full GPU shader evaluation for AI masks (`mask.wgsl` / `map.wgsl`), cached mask planes (`StageCache`/`GpuStages`), cached pin centroids, LUT base64 decode, and BEN2 Metal mask/grid caching & lower peak VRAM |
| **Masking Overlay Opacity** | Opacity slider disabled in `Auto` overlay mode until `O` is toggled | Opacity slider stays active whenever the colored overlay is visible (`Auto` mode, `Show all overlays`, or `O`) |
| **IR / Aerochrome Reset** | `Reset` cleared only `Channel Mixer`, leaving WB, E-6 finish, and roll-off curves behind | `Reset` (`develop.irReset`) resets WB to `As Shot`, `Channel Mixer`, active IR mix, and Chrome E-6 finish / roll-off in one Undo step |
| **Linux Packaging** | Build from source only | Prebuilt pure-Rust `.deb` (Debian/Ubuntu) and `.rpm` (Fedora/RHEL/openSUSE) packages |
| **IR Workflows & MIDI** | Full IR-False-Color, IR-Mono, Aerochrome, SuperBlue, Mono/Debayer, Open AI Masks, X-Touch Mini MIDI | 100% parity with all `0.22` IR features, profiles, and X-Touch Mini MIDI controller |

**macOS (Apple Silicon, `aarch64`):**
1. Download `LightCraft-IR-*-macos-aarch64.dmg` (pure Rust, `MIT OR Apache-2.0`, without LibRaw).
2. Open the DMG and drag **`LightCraft IR.app`** into `/Applications`.
3. Because community fork builds are ad-hoc signed, on first launch run:
   ```sh
   xattr -dr com.apple.quarantine "/Applications/LightCraft IR.app"
   ```
   *(or allow it in **System Settings → Privacy & Security → Open Anyway**).*

**Windows (`x64`, portable):**
1. Download `LightCraft-IR-*-windows-x64-portable.zip` (pure Rust, `MIT OR Apache-2.0`, static CRT — no VC++ redistributable required).
2. Extract the archive and run **`LightCraft-IR.exe`** (CLI `lightcraft-cli.exe` is also included).

**Linux (`x86_64`, `.deb` / `.rpm` — `0.23` Beta):**
1. Download `lightcraft-ir_*.deb` (Debian/Ubuntu) or `lightcraft-ir-*.rpm` (Fedora/RHEL/openSUSE) — pure Rust (`MIT OR Apache-2.0`).
2. Install with `sudo apt install ./lightcraft-ir_*.deb` or `sudo dnf install ./lightcraft-ir-*.rpm`.

> **Note:** Prebuilt releases are pure Rust (`MIT OR Apache-2.0`) and do **not** bundle LibRaw. If you need Nikon High Efficiency NEF (`HE` / `HE★`) decoding, build locally with `--features lightcraft/nikon-he,lightcraft-cli/nikon-he` against a local LibRaw build (see [`IR-FORK.md`](IR-FORK.md)).

## What LightCraft IR adds

- **Five dedicated IR & monochrome workspaces at the top of `Edit`:**
  - **`MONO / DEBAYER`** — sensor-level monochrome RAW debayering (`MonoRaw`, `MonoEqualized` with Global and 2D polynomial + `r⁴` Adaptive phase equalization + local residual, `MonoSuperpixel`, single-channel extraction), post-equalization 8-neighbor hot/dead pixel suppression, 29 clean-room monochrome film presets (H&D curve, 7 base curves, edge-preserving NR, halation, 6 print toners), and Adams Zone ticks on the histogram.
  - **`IR-FALSE-COLOR`** — wide DCP-free IR WB (`Color` + `wb.irTemp`/`wb.irTint` ±200) with opt-in legacy `.dcp` toggle (`Enable DCP selection (legacy)`), white-balance (`W`) and neutral mixer pickers, `Exposure`, prominent `Swap Red and Blue (sRGB)`, 62 filterable clean-room sRGB false-color mixes (`Swaps`, `Swap Variants`, `Creative`, `Fitted Looks`, `Built-in`) with live hover preview, plus `Vibrance` and `Saturation`.
  - **`IR-MONO`** — neutral pickers, 7 infrared monochrome mixes (`Mono from Red (IR)`, `IR Mono Swap BW`, and classic B&W IR/colour filter mixes), plus `Exposure`, `Contrast`, `Whites`, `Blacks`, `Clarity`, and `Dehaze`.
  - **`AEROCHROME`** — clean-room Classic E-6 (`Standard`, `Deep Crimson`, `Lite`, `Compatible`, `Portrait`, balanced/high-red bands) and 80A looks (zero R↔B swap), OkLCh finishes, film highlight roll-off curve, wide DCP-free **`Filter Neutral WB`** beyond `2000 K` (`develop.irChromeNeutral`), opt-in legacy Chrome `.dcp` profiles, `Exposure`, `Vibrance` / `Saturation`, `Foliage & Sky HSL`, and `Primary Calibration`.
  - **`IR-SUPERBLUE`** — 7 dual-band sky base matrices (`Snow Cobalt`, `Vivid Gold`, `Cobalt Gold`, `Vivid Orange`, `Autumn Amber`, `Coral Azure`, `Neutral Tame`) paired with a native Cartesian OkLab foliage palette (`Base`, `Yellow`, `Orange`, `Red`, `Pink`) on CPU and GPU, protecting cobalt skies, clouds, snow, and neutral stone (`>= 185°` cyan/sky gate).
- **Native MIDI hardware controller (`Behringer X-Touch Mini`, macOS & Windows):** plug-and-play USB MIDI (`midir`) with 4 IR-first banks (`Light & IR WB`, `Effects, Color & Film`, `IR Channel Mixer`, `Aerochrome HSL`), `Crop` / `Original` / `Masking` (auto-routing knobs to the active mask) / `WB Picker` toggle, Fine mode, push-to-reset, Undo grouping, bidirectional LED rings, 60 mm fader zoom, and optional `xtouch-mini.json` override.
- **Accurate IR white balance, neutral mixes & highlight protection:** singularity-free `wb.irTemp` / `wb.irTint` (`±200`) for DCP-free RAWs on built-in `Color`, clean spectral camera matrices for extreme-WB IR RAWs, perceptual Temp/Tint projection across all 6 RGB channel permutations, `1300 K` lower Kelvin floor, post-WB `HueSatMap` / `LookTable` evaluation for both `.dcp` profiles and DNGs, `HighlightClipMap` highlight neutrality under strong WB shifts (with `sensor_basis` condition guard), and single-step `Undo` swap reset on profile switch.
- **Open AI Masking (`SAM 2.1`, `BEN2`, `EoMT`, `OWLv2`):** permissive Apache-2.0 / MIT local interactive segmentation, foreground matting (with degenerate landscape-fill fallback), semantic Subject/Sky/Background masks, and open-vocabulary text masks alongside SAM 3 ([`tools/install-open-masks.sh`](tools/install-open-masks.sh)).
- **Soft gamut compression (`ir_gamut`):** ACES Reference Gamut Compression on CPU and GPU (active only with a user `.dcp` or non-neutral channel mixer) to prevent flat yellow/cyan fills in saturated IR skies while leaving normal photos untouched.
- **Camera-bound `.dcp` profiles & Lightroom recovery:** `.dcp` profiles match strictly by `UniqueCameraModel` and recover missing camera/lens metadata from imported `.lrcat` catalogs and RAW EXIF headers.
- **Extended RAW decoding:** compressed 12-bit Olympus `.ORF` support (`ir_olympus12`), optional local Nikon High Efficiency `.NEF` (`HE` / `HE★`), and automatic NEF capability re-probe.
- **Standalone macOS app, Linux `.deb`/`.rpm`, & isolated Alpha/test flavors:** distinct infrared praying-mantis app icon, disabled upstream auto-update checks, isolated side-by-side `LightCraft IR 0.23 Alpha` / feature test macOS bundles (`tools/install-macos-app.sh`), and Linux `.deb` / `.rpm` packaging (`tools/package-linux-ir.sh`).

## Quick IR Workflow

1. **False-Color IR (`550–720 nm`):** Open **`Edit ▸ IR-FALSE-COLOR`**, pick an **IR `.dcp`** profile (or stay on built-in `Color`), click **`W`** (or the neutral mixer target) on white foliage/clouds/neutral stone, adjust **`Exposure`**, then apply **`Swap Red and Blue (sRGB)`** or choose a recipe from `Swaps` / `Swap Variants`.
2. **SuperBlue IR (`470 / 590 nm`):** Open **`Edit ▸ IR-SUPERBLUE`**, balance white/clouds with **`W`**, choose a dual-band sky base (`Cobalt Gold`, `Snow Cobalt`, etc.), and tune foliage (`Yellow`, `Orange`, `Red`, `Pink`) via the OkLab foliage palette.
3. **Aerochrome / IRChrome:** Open **`Edit ▸ AEROCHROME`**, click **`Filter Neutral WB`** (or pick WB on clouds/grey), select a **Classic E-6** or **80A** base look + `E-6 Finish`, and refine **`Foliage & Sky HSL`** or **`Primary Calibration`**.
4. **Monochrome IR (`720 / 850 nm`):** Open **`Edit ▸ IR-MONO`**, balance foliage/neutral grey with **`W`**, pick **`Mono from Red (IR)`** or `IR Mono Swap BW`, and shape tonal contrast.
5. **Native Monochrome RAW:** Open **`Edit ▸ MONO / DEBAYER`** (or the `Debayer` panel), pick `MonoEqualized` (`Adaptive` or `Global`) for Bayer phase equalization and apply one of the 29 film presets.

## Building from source (macOS & Linux)

See [`AGENTS.md`](AGENTS.md), [`IR-FORK.md`](IR-FORK.md), and [`docs/IR-FORK-INVENTORY.md`](docs/IR-FORK-INVENTORY.md).

```sh
./tools/install-macos-app.sh --flavor alpha --install   # macOS side-by-side 0.23 Alpha app
./tools/package-linux-ir.sh --formats "deb rpm"         # Linux .deb and .rpm via nfpm
```

On macOS, add `--nikon-he` if you have a local LibRaw build in `~/Documents/_vendor/LibRaw` (or `LIBRAW_DIR`), or `--dmg dist/release/LightCraft-IR.dmg` to build a pure-Rust DMG. Use `--flavor ir` when targeting master `LightCraft IR.app`.

## Compatibility & Licence

Develop settings written by LightCraft IR store extra IR fields (`ir_mix`) that upstream LightCraft ignores and drops when saving — avoid editing the same library simultaneously with both builds.

Licensed under `MIT OR Apache-2.0` ([`LICENSE-MIT`](LICENSE-MIT), [`LICENSE-APACHE`](LICENSE-APACHE), [`NOTICE`](NOTICE)), as upstream. The ArtCraft name, wordmark, and logos are trademarks of the ArtCraft Team (`docs/brand/` is excluded per upstream's licence). Maintained independently by [Alexandr Korolev](https://cv.irchrome.art/) at [irchrome.art](https://irchrome.art) and [t.me/revvoensovet](https://t.me/revvoensovet); not affiliated with or endorsed by ArtCraft. No Adobe camera profiles, lens profiles, or third-party LUTs are included in this repository ([`assets/ATTRIBUTION.md`](assets/ATTRIBUTION.md)).
