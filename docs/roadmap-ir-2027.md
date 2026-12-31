# LightCraft IR — 2027 Strategy & Roadmap

> **Status:** Active plan · **Latest release:** `v0.24.0-ir.1-beta.3` (`ir` branch on upstream `v0.24.0`, 5 standalone spectral editions) · **Updated:** 2026-12-31
>
> This document tracks **LightCraft IR** fork strategy and 2027 milestones. Upstream parity tracking stays untouched in [`ROADMAP.md`](../ROADMAP.md).

## 1. Strategic Position

**Library ownership.** After closing one editor, try opening its library from another edition. It must refuse before any catalog write. Verify that same-edition updates, moves, multiple series libraries, explicit paths and recent lists preserve ownership. Keep older unmarked libraries intact until a separate copy-and-verify migration is available. Include the original editor's recent list and file associations in release qualification.

**Desktop pilot.** Evaluate the red-foliage and monochrome workflows sequentially before expanding to the other editions. Allow one participating desktop per user across editions and repeated launches. Test both launch orders with the original through the common launcher, simultaneous attempts, recovery after a crash and a single-edition rollback. Keep edition settings and libraries separate. Defer concurrent editing and live handoff between windows. Development and independent headless tests can still run in parallel. Stage B (`IR-05`–`IR-09`: per-edition library ownership and single-desktop lock, edition-scoped tools and hidden-edit guardrails, 4-action reset contract, anchored log-gain Fine WB with dual resets, non-invasive build fingerprints with single-edition rollback rehearsal, and reference RAW WB protocol) and Stage C (`IR-10`–`IR-12`) are verified on `ir`. On 2026-12-29 the owner approved `IR-12` (decision `B19`, Option 1) to continue separate desktop editions and proceed through Stage D. Stage D (`IR-13`–`IR-17`, `0.24.0-ir.1-stage-d`, `nikon-he`) is verified on Windows: dual False Color + BWIR virtual copies (`exact_bytes = true`, `OKLab ΔE = 0.00000000`), tag-gated `IR Blue` (`develop.superBlueAuto`) + foreign-style cleanup, style-invariant pre-WB per-channel clipping (`photo.channelClip`) + zero-edit cross-edition selection lists (`library.exportSelectionList`/`importSelectionList`), verified clean-room filter & sensor knowledge base in `ir-profiles-hub` (`200b6d5`), and global IR mix `Strength` / `Preserve Luminance` (`develop.irMixParams`, CPU = GPU `dx12` within `1` LSB). Stage E (`IR-18`–`IR-24`, `0.24.0-ir.1-stage-e`, `nikon-he`) is now verified on Windows with `IR-01` byte-exact parity against Stage D (`defaultFieldsOmitted = true`, `exact_bytes = true`, `OKLab ΔE = 0.00000000` on all 5 pairs), 0-line LF exporter parity with `ir-profiles-hub` (`62` recipes, `102` skipped), and native `dx12` UI + UIA accessibility tree verification (`321` nodes): dual grey pickers (`preMixSource` vs `postWbMixer`) + conflict-safe `lcir:` XMP sidecars (`IR-18`), hidden pre-mix vs post-mix foliage-ratio audit (`IR-19`, `uiExposed: false`, never labeled `NDVI`), 3-frame monochrome trichromy alignment using `develop_mono` + `zncc_translation` fallback and real-world motion refusal on 24.2 MP Panasonic DC-S5 Mono `.RW2` (`IR-20`), research-only minus-blue 3×3 evaluator (`IR-21`, `auto_enable: false`), pre-WB linear UV IR-leak measurement & paired 16-bit LinearRaw DNG gating (`IR-22`), honest `.cube` 3D LUT equivalence audit refusing saves without `acknowledgeLimitations` (`IR-23`), and goal-to-verified-filter selector (`IR-24`, `auto_apply: false`).

**LightCraft UV edition (`IR-25`, v1 + v2 shipped).** The dedicated **LightCraft UV (320–400 nm)** compile-time locked desktop edition (`edition = "uv"`, `LightCraft-UV.exe`) now ships alongside `IR`, `Mono`, `IRChrome`, and `SuperBlue`, implementing `UV-REFLECTED`, `UV-BG / BEE`, `UV-FLUORESCENCE`, and `UV-CALIBRATION` (`docs/UV-SPEC.md`, `IR-22` pre-WB IR-leak safety gates, and `IR-18` `lcir:` XMP isolation). Field calibration validation on paired same-scene `UV + ~850 nm` RAW captures remains queued as P0 validation work on the `uv` branch.

LightCraft IR has crossed the core feature-parity threshold for infrared and monochrome photography: wide DCP-free IR white balance, Aerochrome Classic E-6 & 80A with skin-tone protection and 6 Look Presets, SuperBlue dual-band OkLab foliage, 62 clean-room false-color mixes, sensor-level Monochrome RAW debayering + 29 film looks, GPU-accelerated open local AI masking (`SAM 2.1`, full `wgpu` `BEN2` & `EoMT`, `OWLv2`), keyword-driven Edit section auto-opening, and native USB MIDI control.

In **2027**, the goal shifts from adding isolated features to building a **complete, fast, end-to-end spectral photography ecosystem** — covering **Infrared (550–850 nm), Aerochrome / 80A, SuperBlue, Monochrome Sensors, and Ultraviolet (320–400 nm)** — from fast culling to multi-device storage sync and a focused mobile companion.

### Recently Landed on `ir` (Dec 23–26, 2026 — ahead of Q1 schedule)

- **Upstream `v0.24.0` Rebase (`0.24.0-ir.1-beta.1`):** full 29-commit IR stack rebased cleanly onto upstream `v0.24.0` (`3fce8cc39`), integrating grouped mask sections, per-mask `AlphaCache`, GPU `SpotMode::Fill`, transactional mask paste, `KelvinScale` (`1300 K` floor), and `v0.24` pipeline fast paths.
- **Per-Mask Local IR Channel Mixing & Pre-IR AI Cache (`34800497f`, `412eec101`):** independent per-mask sRGB channel permutations (`Inherit`, `Base`, `Swap R↔B`, `Swap R↔G`, `Swap G↔B`, `Rotate R→G→B`, `Rotate R→B→G`) with `Strength`, `Preserve Luminance`, CPU/GPU parity, and pre-IR `segment_key` normalization keeping AI mask caches warm across global IR swaps.
- **Performance Pack, Full `wgpu` AI Masking & `v0.23.0-ir.1-beta.3` Release:** GPU tile noise model (`nrcj.wgsl`), GPU `highlight_clip` white balance (`map.wgsl`), faster AI mask guided filter, lazy IR panel work, and **full `BEN2` matting + `EoMT` panoptic segmentation running natively on `wgpu`** (Metal / Vulkan / DX12), shipped in `v0.23.0-ir.1-beta.3`.
- **Keyword-Driven Edit Section Auto-Opening (`#4`, `0836b3586`):** selecting a photo tagged with filter keywords (`590nm`, `aerochrome`, `superblue`, `irmono`, `debayer`, or custom aliases in `Settings ▸ IR Keywords`) automatically opens the corresponding IR Edit workspace.
- **Canonical Upstream Fork Guard CI (`#5`, `e972ac91c`):** `ir-ci.yml` compares the fork directly against canonical `upstream/main`.
- **Behringer X-Touch Mini Mode-Aware V2 (`1fe933dea`, `44c8820d9`, shipped in `beta.3`):** 5-mode IR workflow with hardware-icon bottom row, AI masks, fullscreen-safe switching, and Windows WinMM output-port tracking.
- **Public Community Launch & Ecosystem Positioning:** published 590 nm and Aerochrome showcases, clarified complementary desktop-catalog positioning alongside upstream LightCraft and browser darkrooms like `irlab.uk`.

### Four Pillars for 2027

1. **Daily-Driver Speed & IR Culling:** ship the merged `wgpu` performance pack in `beta.3`, sync onto upstream `v0.24.0`, and build **Quick Culling Preview Look** — eliminating the broken camera-JPEG preview problem when culling IR/UV shoots.
2. **Full-Spectrum Depth (UV, Flat-Field, Mono Sensors):** dedicated **UV 320–400 nm** multi-filter processing, linear **Flat-Field Calibration** (eliminating filter-induced colour vignetting, dust, and monochrome sensor non-uniformity), native non-Bayer monochrome sensor support, and GPU **Spectral Masking** R&D.
3. **Tactile Multi-Controller Workflow:** merge X-Touch Mini Mode-Aware V2 and evolve `crates/ir-controller` into a unified device/profile layer adding **TourBox Elite**, in-app Preferences profiles, and culling bindings.
4. **Open Storage Sync (BYO Storage) → Focused Android Companion → Future Web:** instead of a standalone browser tab with no storage, design an **open catalog/proxy/settings sync protocol** over user-owned storage (S3 / Cloudflare R2 / WebDAV / NAS) that powers a focused **Android spectral companion** (`IR / UV / Mono / Aerochrome / SuperBlue` + culling) in late 2027 and lays the foundation for a cloud Web workspace in 2028.

### Ecosystem Pipeline Vision

```mermaid
flowchart LR
    Cam["Camera / Card"] --> Sync["Open Sync & BYO Storage\n(NAS / WebDAV / S3 / R2)\nRAW + Smart Proxy + Develop JSON"]
    Sync <--> Desktop["LightCraft IR Desktop\nmacOS · Windows · Linux\nFull Catalog · GPU AI Masks · TourBox/MIDI · Export"]
    Sync <--> Mobile["LightCraft IR Mobile (Android)\nFocused 6-Mode Spectral Studio\nIR · Aerochrome · SuperBlue · Mono · UV + Culling"]
    Sync -. "Phase 2 (2028)" .-> Web["Web Workspace over Storage\nRemote Culling · Galleries · Quick Spectral Edit"]
```

---

## 2. Quarterly Roadmap (2027)

### Q1 2027 (Jan–Mar) — `v0.23-ir` (`beta.3`, shipped) → `v0.24-ir`: IR Culling, Controllers, Upstream `v0.24` & UV R&D

- **[Done — shipped in `v0.23.0-ir.1-beta.3`] Performance Pack, Full `wgpu` AI Masking, X-Touch Mini V2 & Keyword Routing:** GPU tile noise model, GPU `highlight_clip` WB, fast AI mask guided filter, lazy IR panels, full `wgpu` `BEN2` + `EoMT` inference, Mode-Aware V2 MIDI workflow + WinMM fix, and keyword-driven IR Edit section opening (`#4`).
- **[Done on `ir` (`0.24.0-ir.1-beta.1`)] Upstream `v0.24.0` Sync & Per-Mask IR Channel Mixing:** `ir` stack rebased onto upstream `v0.24.0` (`3fce8cc39`), including per-mask local IR channel permutations (`IR Channel Mix`) and pre-IR AI embedding cache preservation.
- **[P0] Quick Culling Preview Look (IR Culling MVP):** fast non-destructive live preview look in Grid/Loupe (`720nm Swap`, `Aerochrome E-6`, `SuperBlue`, `IR-Mono`) so photographers cull by real IR colour instead of magenta camera JPEGs, paired with raw per-channel IR highlight clipping warnings and keyboard/controller culling shortcuts.
- **[P0] Multi-Controller Architecture (Device Layer + TourBox Elite):** refactor `crates/ir-controller` (building on landed X-Touch Mini V2) into a clean multi-device/profile layer with Preferences UI, and add **TourBox Elite** support (USB-C / BLE + haptic dial steps + IR/culling bindings).
- **[P1] UV Processing R&D (`UV-SPEC.md`):** research UV photography workflows across filter stacks (Baader U, ZWB2+BG39, Kolari U, LaLaU, UV+IR dual-band), PTFE white balance, NIR leakage behaviour, and camera UV response; assemble clean-room UV test corpus.
- **[P2] Optics, UX Benchmark & Hub Sync:** fix `Local`-mode `lens_refresh` / `photo.chooseLensProfile`, complete clean-room black-box UX evaluation of browser IR tools (`irlab.uk`) to sharpen onboarding/culling ergonomics, optional `NikonNEFInfo 0xc7d5` for local `nikon-he` builds, and sync `742/760nm` & `550nm` recipes from `ir-profiles-hub`.

### Q2 2027 (Apr–Jun) — `v0.24-ir` (`beta.2`+): UV Processing, Flat-Field, Mono Sensors & Culling v2

- **[P0] UV 320–400 nm Workspace (v1):** dedicated UV processing section supporting multiple UV filter profiles, wide UV WB (PTFE / neutral reference), NIR-leakage mitigation, and false-color UV palettes.
- **[P1] Flat-Field Calibration:** load a linear flat-field reference frame (ExpoDisc / PTFE / diffused field) per `camera + lens + filter + aperture` to remove filter colour vignetting, monochrome sensor non-uniformity, and optical dust/hotspots in linear RAW space.
- **[P1] Native Non-Bayer Monochrome Sensor Support:** direct monochrome RAW ingest (e.g., Panasonic S5 Mono and similar converted/native mono bodies) + extended `mono-ir` film looks.
- **[P1] IR Culling v2:** focus-peaking / sharpness overlay for manual/IR focus-shift lenses, side-by-side compare improvements, and batch import culling presets.
- **[P2] R&D Spike — GPU Spectral Mask (IR-Index):** fast `<1 ms` GPU pre-swap channel-ratio mask (NDVI-style Foliage / Sky / Skin-Neutral separation) evaluated on real portrait and landscape sets before committing to production UI.

### Q3 2027 (Jul–Sep) — `v0.25-ir` (Release Candidate): Open Storage Sync, AI Model Manager & Community Polish

- **[P0] Open Sync & Storage Protocol (BYO Storage) + Desktop MVP:** design and ship an open, storage-agnostic sync protocol (`catalog delta`, non-destructive develop JSON/XMP, lightweight smart proxies) supporting S3/R2, WebDAV, and local NAS — enabling multi-device workflows without mandatory SaaS hosting costs.
- **[P1] In-App Open AI Model Manager:** one-click download, SHA-256 verification, and management of `SAM 2.1`, `BEN2`, `EoMT`, and `OWLv2` directly inside Settings (replacing manual shell scripts).
- **[P1] Onboarding & Shareable Recipe Packs:** first-run filter quickstart ("What filter do you shoot?"), bundled clean-room sample RAWs, and JSON import/export for community IR mix packs.
- **[P2 / Conditional] IR Lens Hotspot Removal:** manual radial brightness + colour-cast hotspot corrector once a sunny-day f/8–f/16 hotspot test corpus is available (summer 2027).

### Q4 2027 (Oct–Dec) — `LightCraft IR 1.0` & Focused Mobile Companion

- **[P0] LightCraft IR 1.0 Desktop Release:** streamlined distribution (Homebrew Cask, Windows installer/Winget, Flatpak/AUR alongside `.deb`/`.rpm` and DMG), polished Lightroom `.lrcat`/XMP migration, and full EN/RU workflow guides on [irchrome.art](https://irchrome.art).
- **[P1] LightCraft IR Mobile (Android Alpha — Phones & Tablets):** focused native companion built on the pure-Rust `lightcraft-raw` + `lightcraft-pipeline` core, intentionally scoped to **6 spectral modes (`IR-False-Color`, `Aerochrome`, `SuperBlue`, `IR-Mono`, `Mono`, `UV`) + Quick Culling + Open Storage Sync** rather than full desktop bloat.
- **[P2] Web + Storage Architecture Blueprint (2028):** technical design for a cloud Web workspace layered directly over the Q3 Open Sync & Storage protocol, ready to execute once dedicated hosting/engineering resources are allocated.

---

## 3. Non-Goals for 2027

- **No standalone browser-only WASM editor without storage sync:** desktop users already have native binaries, and mobile browsers provide poor ergonomics for large RAW workflows; Web returns in 2028 on top of Open Storage Sync.
- **No full Lightroom-Classic feature clone on mobile:** Android stays laser-focused on spectral develop (`IR / UV / Mono / Aerochrome / SuperBlue`), culling, and sync.
- **No speculative hotspot tuning without measured sunny-day data:** manual IR hotspot removal waits for a real f/8–f/16 test corpus (while Flat-Field covers calibrated lens/filter shading cleanly).
- **Clean-room & pure-Rust public releases remain non-negotiable:** public binaries stay `MIT OR Apache-2.0` with zero bundled proprietary profiles or LGPL decoders.
