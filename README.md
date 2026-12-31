# LightCraft IR

A free, open-source, pure-Rust photo library and non-destructive RAW editor for **infrared and monochrome photography** — an independent fork of [storytold/lightcraft](https://github.com/storytold/lightcraft) rebased on upstream `v0.24.0`.

Open an IR RAW file, set white balance where you want it, swap channels or dial in an Aerochrome look, and keep editing non-destructively — **no custom DCP profiles, no intermediate TIFFs**.

- **Author:** [Alexandr Korolev](https://cv.irchrome.art/)
- **Website:** [https://irchrome.art](https://irchrome.art)
- **Telegram:** [https://t.me/revvoensovet](https://t.me/revvoensovet)
- **2027 Roadmap:** [`docs/roadmap-ir-2027.md`](docs/roadmap-ir-2027.md)
- **Upstream:** [https://github.com/storytold/lightcraft](https://github.com/storytold/lightcraft)

![LightCraft IR — 590 nm Before/After (praying mantis on stone, built-in Color profile + IR Swap Amber)](docs/images/ir-590nm-mantis-showcase.jpg)
*590 nm daylight RAW (`Nikon Z f` full-spectrum, 590 nm filter, Laowa 15 mm macro): starting red RAW render → blue sky and golden foliage using built-in `Color` wide IR WB + `IR Swap Amber` in `IR-FALSE-COLOR`.*

---

## Showcase: 590 nm & Aerochrome

### Four 590 nm interpretations from a single RAW (Survey view)

All four frames below come from **one 590 nm RAW file** (Alexander Tamanyan monument, Yerevan), stacked as virtual copies inside LightCraft IR with a shared local AI `Subject` mask — no custom DCPs and no round-trip TIFFs: `IR Swap Soft Green`, `IR Swap Intense`, `IR Warp R from B`, and `IR Cyclic Swap (Green -40 / Blue -30)`.

![LightCraft IR — Four 590 nm interpretations of one RAW in Survey view](docs/images/ir-590nm-survey-showcase.jpg)

### Aerochrome / Kolari IR Chrome — Skin-Safe Portrait & Deep Crimson

Take the same Kolari IR Chrome RAW in two different directions directly inside `AEROCHROME` — keeping skin tones natural with **`Classic E-6 — Portrait`** + **`Summer Vintage`** (left), or pushing foliage to rich crimson against blue skies with **`Classic E-6 — Deep Crimson`** (right).

| Portrait skin protection (`Classic E-6 — Portrait` + `Summer Vintage 85%`) | Deep crimson foliage (`Classic E-6 — Deep Crimson`) |
|---|---|
| ![LightCraft IR — Aerochrome Portrait Before/After](docs/images/ir-aerochrome-portrait-showcase.jpg) | ![LightCraft IR — Aerochrome Deep Crimson Before/After](docs/images/ir-aerochrome-crimson-showcase.jpg) |

---

## Why a dedicated IR batch editor?

If a single channel-swap profile in Lightroom covers everything you shoot, that is a rock-solid workflow. LightCraft IR is built for photographers who want a dedicated native studio for full-spectrum and infrared shoots:

- **Keep visible-light and infrared archives separate.** Folders, ratings, virtual-copy stacks, and batch Copy/Paste/Sync are built around IR workflows from the start — including automatically recomputing local GPU AI `Subject` / `Sky` / `Background` masks per target photo when syncing edits across a shoot, and opening the matching IR Edit section automatically from photo keywords (`Settings ▸ IR Keywords`).
- **Finer control than a single R↔B swap.** Wide DCP-free IR white balance (`±200`) with highlight protection so bright skies and lens flares stay neutral instead of turning neon yellow/green; swap-aware perceptual Temp/Tint sliders that keep Blue↔Yellow and Green↔Magenta intuitive after any channel permutation; soft ACES gamut compression before mixing; 62 sRGB false-color mixes with live hover preview; dedicated **Aerochrome / 80A** (with E-6 highlight roll-off, 6 Look Presets, and skin-safe portrait rendering), **SuperBlue** (OkLab foliage tuning that protects cobalt skies), **IR-Mono**, and sensor-level **Monochrome RAW debayering** with 29 film looks.
- **Physical editing controllers.** Plug-and-play USB MIDI support for the **Behringer X-Touch Mini** (macOS & Windows) with a **Mode-Aware V2** 5-mode × 7-group IR workflow (`IR-FALSE-COLOR`, `IR-MONO`, `MONO / DEBAYER`, `AEROCHROME`, `IR-SUPERBLUE`), hardware-icon bottom row (`Undo`, `Redo`, `Prev`, `Next`, `Mode ↻`, `Reject`, `Pick`, `WB Picker`), local AI mask creation & routing, LED ring feedback, and grouped Undo — with **TourBox Elite** support planned next.
- **Respect for upstream LightCraft and the wider IR ecosystem.** Keeping LightCraft IR as an independent fork lets upstream LightCraft stay clean and focused on visible-light photography while giving IR/monochrome work room to breathe. It also complements browser-based tools like `irlab.uk` (which shine as instant offline WebAssembly darkrooms and filter-stacking labs on any device) by focusing on a native GPU-accelerated desktop library for working through hundreds of IR RAWs at a time.

---

## Download (macOS, Windows & Linux)

Two beta tracks are available on [GitHub Releases](https://github.com/irchrome/lightcraft/releases) — **0.24 Beta** (recommended, rebased on upstream `v0.24.0`) and **0.23 Beta** (previous `v0.23.0` baseline kept available during the transition):

| Release | Upstream base | Platforms | Link |
|---|---|---|---|
| **0.24.0-ir.1-beta.3** *(recommended)* | `v0.24.0` | Five standalone editions (`IR`, `Mono`, `IRChrome`, `SuperBlue`, `UV`): Windows (`x64` portable ZIP), Linux (`x86_64` `.deb` / `.rpm`), macOS (`aarch64` DMG) | [Download v0.24.0-ir.1-beta.3](https://github.com/irchrome/lightcraft/releases/tag/v0.24.0-ir.1-beta.3) |
| **0.23.0-ir.1-beta.3** *(previous beta)* | `v0.23.0` | macOS (`aarch64` DMG), Windows (`x64` portable ZIP), Linux (`x86_64` `.deb` / `.rpm`) | [Download v0.23.0-ir.1-beta.3](https://github.com/irchrome/lightcraft/releases/tag/v0.23.0-ir.1-beta.3) |

> **Before updating from `0.23` or `0.22`:** `0.24.0-ir.1-beta.3` upgrades existing catalogs from format `17` to **format `30`** (older `0.23` / `0.22` builds cannot open format `30` catalogs). Native editions isolate their own libraries via `lightcraft-library.json` (`ir`, `mono`, `irchrome`, `super-blue`, `uv`); LightCraft automatically writes a `.snap.v*` backup before upgrading, and we still recommend backing up your library and `prefs.json` first.

### Differences between 0.24 Beta and 0.23 Beta

| Area | `0.23.0-ir.1-beta.3` | `0.24.0-ir.1-beta.3` |
|---|---|---|
| **Upstream Base & Rendering Process** | Upstream `v0.23.0` (`Process V19`) | Upstream `v0.24.0` (`Process V28`): highlight-preserving Exposure on JPEG/PNG/TIFF (`V22`), per-channel DCP tone curves (`V23`), flat Paint vignette (`V24`), smooth RAW Tint at low temperatures (`V26`), monotone camera chroma (`V28`), **Convert Negative**, XMP 3D LUT color tables, Global Color Grading wheel, WB loupe, Color Mixer range preview, Color Range area drag, and dockable/floating scopes |
| **Per-Mask Local IR Channel Mixing** | Global IR channel swap only | Independent per-mask **`IR Channel Mix`** (`Inherit`, `Base`, `Swap R↔B`, `Swap R↔G`, `Swap G↔B`, `Rotate R→G→B`, `Rotate R→B→G` with `Strength` & `Preserve Luminance`) on CPU and GPU, plus AI mask cache preservation across global IR swaps |
| **GPU & Masking Engine** | Fork `StageCache` mask cache + `wgpu` `BEN2` / `EoMT` | Upstream `v0.24.0` per-mask `AlphaCache` + GPU 16-bit SDR / linear float export + GPU Lens Blur + GPU pressure-sensitive brushes, combined with the fork's full `wgpu` `BEN2` / `EoMT` inference and GPU `HighlightClipMap` WB |
| **RAW & Camera Support** | Fork `ir_olympus12` ORF fallback + optional Nikon HE | Upstream `craft-raw` compressed Olympus/OM System ORF decoder (`ORF_DECODER_VERSION`), Nikon Z camera sharpening/NR defaults, Sony downsized ARW WB fixes, Fujifilm recipes, plus fork mono debayer and optional Nikon HE |
| **IR Workflows, Aerochrome & MIDI** | Aerochrome Look Presets + Skin-Safe Portrait, `sinh` wide IR WB, X-Touch Mini V2, IR Keywords | All `0.23` IR workflows carried forward intact alongside upstream's per-photo `Infrared camera look` (`develop.infrared`) and catalog format `30` |

**macOS (Apple Silicon, `aarch64`):**
1. Download `LightCraft-IR-*-macos-aarch64.dmg` (pure Rust, `MIT OR Apache-2.0`, without LibRaw).
2. Open the DMG and drag **`LightCraft IR.app`** into `/Applications`.
3. Because community fork builds are ad-hoc signed, on first launch run:
   ```sh
   xattr -dr com.apple.quarantine "/Applications/LightCraft IR.app"
   ```
   *(or allow it in **System Settings → Privacy & Security → Open Anyway**).*

**Windows (`x64`, portable — 5 standalone editions):**
1. Download the archive for your edition (`lightcraft-ir-*-windows-x64-portable.zip`, `lightcraft-mono-*`, `lightcraft-irchrome-*`, `lightcraft-superblue-*`, or `lightcraft-uv-*` — pure Rust, `MIT OR Apache-2.0`, static CRT, no VC++ redistributable required).
2. Extract the archive and run the edition's binary (**`LightCraft-IR.exe`**, **`LightCraft-Mono.exe`**, **`LightCraft-IRChrome.exe`**, **`LightCraft-SuperBlue.exe`**, or **`LightCraft-UV.exe`**; CLI is included).

**Linux (`x86_64`, `.deb` / `.rpm` — 5 side-by-side editions):**
1. Download `lightcraft-<edition>_*.deb` (Debian/Ubuntu) or `lightcraft-<edition>-*.rpm` (Fedora/RHEL/openSUSE) for `ir`, `mono`, `irchrome`, `superblue`, or `uv` — pure Rust (`MIT OR Apache-2.0`).
2. Install with `sudo apt install ./lightcraft-<edition>_*.deb` or `sudo dnf install ./lightcraft-<edition>-*.rpm`.

> **Heads-up for Nikon shooters:** Prebuilt releases are pure Rust (`MIT OR Apache-2.0`) and do **not** bundle LibRaw. For Nikon High Efficiency NEFs (`HE` / `HE★`), the prebuilt beta falls back to the embedded JPEG preview — convert those files to DNG first, or build locally with `--features lightcraft/nikon-he,lightcraft-cli/nikon-he` against a local LibRaw build (see [`IR-FORK.md`](IR-FORK.md)).

## What LightCraft IR adds

- **Five dedicated IR & monochrome workspaces at the top of `Edit` (with keyword auto-opening):**
  - **`MONO / DEBAYER`** — sensor-level monochrome RAW debayering (`MonoRaw`, `MonoEqualized` with Global and 2D polynomial + `r⁴` Adaptive phase equalization + local residual, `MonoSuperpixel`, single-channel extraction), post-equalization 8-neighbor hot/dead pixel suppression, 29 clean-room monochrome film presets (H&D curve, 7 base curves, edge-preserving NR, halation, 6 print toners), and Adams Zone ticks on the histogram.
  - **`IR-FALSE-COLOR`** — wide DCP-free IR WB (`Color` + `wb.irTemp`/`wb.irTint` ±200 with `sinh` slider decrowding), opt-in legacy `.dcp` toggle (`Enable DCP selection (legacy)`), white-balance (`W`) and neutral mixer pickers, `Exposure`, prominent `Swap Red and Blue (sRGB)`, 62 filterable clean-room sRGB false-color mixes (`Swaps`, `Swap Variants`, `Creative`, `Fitted Looks`, `Built-in`) with live hover preview, plus `Vibrance` and `Saturation`.
  - **`IR-MONO`** — neutral pickers, 7 infrared monochrome mixes (`Mono from Red (IR)`, `IR Mono Swap BW`, and classic B&W IR/colour filter mixes), plus `Exposure`, `Contrast`, `Whites`, `Blacks`, `Clarity`, and `Dehaze`.
  - **`AEROCHROME`** — clean-room Classic E-6 (`Standard`, `Deep Crimson`, `Lite`, `Compatible`, `Portrait`, balanced/high-red bands) and 80A looks (zero R↔B swap), 6 curated Look Presets (`True Crimson`, `Faded Vintage`, `Summer Vintage`, `Autumn Vintage`, `Deep Red & Cobalt`, `Nuclear Magenta`) with `Amount` (`0–150%`) and hover preview, skin-safe `E-6 Finish: Portrait`, film highlight roll-off curve, wide DCP-free **`Filter Neutral WB`** beyond `2000 K` (`develop.irChromeNeutral`), opt-in legacy Chrome `.dcp` profiles, `Exposure`, `Vibrance` / `Saturation`, `Foliage & Sky HSL`, and `Primary Calibration`.
  - **`IR-SUPERBLUE`** — 7 dual-band sky base matrices (`Snow Cobalt`, `Vivid Gold`, `Cobalt Gold`, `Vivid Orange`, `Autumn Amber`, `Coral Azure`, `Neutral Tame`) paired with a native Cartesian OkLab foliage palette (`Base`, `Yellow`, `Orange`, `Red`, `Pink`) on CPU and GPU, protecting cobalt skies, clouds, snow, and neutral stone (`>= 185°` cyan/sky gate).
  - **Keyword-driven section opening:** tagging photos with filter keywords (`590nm`, `aerochrome`, `superblue`, `irmono`, `debayer`, or custom aliases in `Settings ▸ IR Keywords`) automatically opens the right Edit section when you select the photo.
- **Native MIDI hardware controller (`Behringer X-Touch Mini` Mode-Aware V2, macOS & Windows):** plug-and-play USB MIDI (`midir`) with a 5-mode × 7-group IR workflow (`IR-FALSE-COLOR`, `IR-MONO`, `MONO / DEBAYER`, `AEROCHROME`, `IR-SUPERBLUE`), hardware-icon bottom row (`Undo`, `Redo`, `Prev`, `Next`, `Mode ↻`, `Reject`, `Pick`, `WB Picker`), AI mask creation & local routing, Fine mode (`0.25×`), `Grid → Detail → Fullscreen` cycle, push-to-reset, Undo grouping, bidirectional LED rings, and 60 mm fader zoom.
- **Accurate IR white balance, neutral mixes & highlight protection:** pole-free `wb.irTemp` / `wb.irTint` (`±200`) for DCP-free RAWs on built-in `Color`, clean spectral camera matrices for extreme-WB IR RAWs, perceptual Temp/Tint projection across all 6 RGB channel permutations, `1300 K` lower Kelvin floor, post-WB `HueSatMap` / `LookTable` evaluation for both `.dcp` profiles and DNGs, `HighlightClipMap` highlight neutrality under strong WB shifts (CPU + GPU), and single-step `Undo` swap reset on profile switch.
- **GPU-accelerated Open AI Masking (`SAM 2.1`, `BEN2`, `EoMT`, `OWLv2`) & Per-Mask IR Channel Mixing:** permissive Apache-2.0 / MIT local interactive segmentation, foreground matting (with degenerate landscape-fill fallback), semantic Subject/Sky/Background masks, and open-vocabulary text masks running alongside SAM 3 ([`tools/install-open-masks.sh`](tools/install-open-masks.sh)), full `wgpu` GPU neural execution for `BEN2` and `EoMT`, pre-IR embedding cache preservation across global IR swaps, and independent per-mask **`IR Channel Mix`** (`Inherit`, `Base`, `Swap R↔B`, `Swap R↔G`, `Swap G↔B`, `Rotate R→G→B`, `Rotate R→B→G` with `Strength` and `Preserve Luminance`).
- **Soft gamut compression (`ir_gamut`):** ACES Reference Gamut Compression on CPU and GPU (active only with a user `.dcp`, non-neutral channel mixer, or wide IR WB) to prevent flat yellow/cyan fills in saturated IR skies while leaving normal photos untouched.
- **Camera-bound `.dcp` profiles & Lightroom recovery:** `.dcp` profiles match strictly by `UniqueCameraModel` and recover missing camera/lens metadata from imported `.lrcat` catalogs and RAW EXIF headers.
- **Extended RAW decoding:** compressed 12-bit Olympus `.ORF` support (`ir_olympus12`), optional local Nikon High Efficiency `.NEF` (`HE` / `HE★`), and automatic NEF capability re-probe.
- **Standalone macOS app, Linux `.deb`/`.rpm`, & isolated Alpha/test flavors:** distinct infrared praying-mantis app icon, disabled upstream auto-update checks, isolated side-by-side `LightCraft IR 0.24 Alpha` / feature test macOS bundles (`tools/install-macos-app.sh`), and Linux `.deb` / `.rpm` packaging (`tools/package-linux-ir.sh`).

## Quick IR Workflow

1. **False-Color IR (`550–720 nm`):** Open **`Edit ▸ IR-FALSE-COLOR`**, stay on built-in `Color` (or enable legacy `.dcp` profiles), click **`W`** (or the neutral mixer target) on stone/clouds/white foliage, adjust **`Exposure`**, then apply **`Swap Red and Blue (sRGB)`** or choose a recipe from `Swaps` / `Swap Variants`.
2. **SuperBlue IR (`470 / 590 nm`):** Open **`Edit ▸ IR-SUPERBLUE`**, balance white/clouds with **`W`**, choose a dual-band sky base (`Cobalt Gold`, `Snow Cobalt`, etc.), and tune foliage (`Yellow`, `Orange`, `Red`, `Pink`) via the OkLab foliage palette.
3. **Aerochrome / IRChrome:** Open **`Edit ▸ AEROCHROME`**, click **`Filter Neutral WB`** (or pick WB on clouds/grey), pick a **Classic E-6** or **80A** base (`Standard`, `Deep Crimson`, or `Portrait`) + a **Look Preset** (`True Crimson`, `Summer Vintage`, `Autumn Vintage`, etc.), and refine **`Foliage & Sky HSL`** or **`Primary Calibration`**.
4. **Monochrome IR (`720 / 850 nm`):** Open **`Edit ▸ IR-MONO`**, balance foliage/neutral grey with **`W`**, pick **`Mono from Red (IR)`** or `IR Mono Swap BW`, and shape tonal contrast.
5. **Native Monochrome RAW:** Open **`Edit ▸ MONO / DEBAYER`** (or the `Debayer` panel), pick `MonoEqualized` (`Adaptive` or `Global`) for Bayer phase equalization and apply one of the 29 film presets.

## Building from source (macOS & Linux)

See [`AGENTS.md`](AGENTS.md), [`IR-FORK.md`](IR-FORK.md), [`docs/IR-FORK-INVENTORY.md`](docs/IR-FORK-INVENTORY.md), and [`docs/roadmap-ir-2027.md`](docs/roadmap-ir-2027.md).

```sh
./tools/install-macos-app.sh --flavor alpha --install   # macOS side-by-side 0.24 Alpha app
./tools/package-linux-ir.sh --formats "deb rpm"         # Linux .deb and .rpm via nfpm
```

On macOS, add `--nikon-he` if you have a local LibRaw build in `~/Documents/_vendor/LibRaw` (or `LIBRAW_DIR`), or `--dmg dist/release/LightCraft-IR.dmg` to build a pure-Rust DMG. Use `--flavor ir` when targeting master `LightCraft IR.app`.

## Compatibility & Licence

**Desktop pilot (unreleased).** You can install multiple editions side by side. Close the current LightCraft desktop before opening the next one. This includes a second copy, other IR flavors and in-memory sessions, even with separate libraries. The second launch exits with code 3 and leaves the first editor alone. Help, version queries and `lightcraft-cli` remain available.

To include the original desktop, point its shortcut at the new Stable fork executable with `--launch-original` and the absolute path to the original `LightCraft.exe` (Windows) or `lightcraft` executable (Linux, or inside the macOS app bundle). Use the actual executable that stays running. The launcher holds the same lock while it waits. Older or upstream binaries started directly, including from old shortcuts and file associations, bypass this protection. Close any such session first.

On Windows, a shortcut target with both paths quoted looks like this. Replace the two paths with your own.

```text
"C:\Apps\IR\lightcraft.exe" --launch-original "C:\Apps\Original\LightCraft.exe"
```

Keep the launcher running until the original editor closes. Killing the launcher or handing off to another unguarded process releases protection. An inaccessible lock file stops the new launch with code 1. Leave the empty lock file in the user's home directory in place.

Keep separate libraries. Upstream LightCraft drops extra IR fields such as `ir_mix` when saving, even if the two editors run one after another.

**Library ownership in the pilot.** A new native library remembers the edition that created it. The desktop and CLI refuse a different edition before locking or reading the catalog. Within one edition, you can create and switch between as many series libraries as you like. Moving the whole folder or updating the same edition preserves access. Keep `lightcraft-library.json` with the catalog, including in backups. An existing library with no owner, an unreadable marker or a newer marker format stays untouched. Open an older library with the version that created it. Use a fresh folder to start a new one.

The default location is `Pictures/LightCraft IR Libraries/edition-<edition>`. Each edition has its own recent libraries and UI preferences. Choose the edition with `LIGHTCRAFT_IR_FLAVOR` (`mono`, `irchrome`, `bwir-color`, `super-blue` or `ir`). Changing the folder with `--library` or `LIGHTCRAFT_LIBRARY` still checks the owner edition.

For example, launch MONO from PowerShell.

```powershell
$env:LIGHTCRAFT_IR_FLAVOR = 'mono'
.\lightcraft.exe
```

The Stable launcher checks an explicit `LIGHTCRAFT_LIBRARY` before starting the original editor. An unmodified original can still open a marked library from its own menus or recent list. Keep the original in its own folder. The marker guards against mistakes in participating apps. It does not restrict filesystem access or the use of shared photos and sidecars.

Licensed under `MIT OR Apache-2.0` ([`LICENSE-MIT`](LICENSE-MIT), [`LICENSE-APACHE`](LICENSE-APACHE), [`NOTICE`](NOTICE)), as upstream. The ArtCraft name, wordmark, and logos are trademarks of the ArtCraft Team (`docs/brand/` is excluded per upstream's licence). Maintained independently by [Alexandr Korolev](https://cv.irchrome.art/) at [irchrome.art](https://irchrome.art) and [t.me/revvoensovet](https://t.me/revvoensovet); not affiliated with or endorsed by ArtCraft. No Adobe camera profiles, lens profiles, or third-party LUTs are included in this repository ([`assets/ATTRIBUTION.md`](assets/ATTRIBUTION.md)).
