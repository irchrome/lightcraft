# LightCraft IR — 2027 Strategy & Roadmap

> **Status:** Active plan · **Latest release:** `v0.23.0-ir.1-beta.2` (`ir` branch advancing toward `beta.3` / `v0.24-ir`) · **Updated:** 2026-12-24
>
> This document tracks **LightCraft IR** fork strategy and 2027 milestones. Upstream parity tracking stays untouched in [`ROADMAP.md`](../ROADMAP.md).

## 1. Strategic Position

LightCraft IR has crossed the core feature-parity threshold for infrared and monochrome photography: wide DCP-free IR white balance, Aerochrome Classic E-6 & 80A with skin-tone protection and 6 Look Presets, SuperBlue dual-band OkLab foliage, 62 clean-room false-color mixes, sensor-level Monochrome RAW debayering + 29 film looks, GPU-accelerated open local AI masking (`SAM 2.1`, full `wgpu` `BEN2` & `EoMT`, `OWLv2`), keyword-driven Edit section auto-opening, and native USB MIDI control.

In **2027**, the goal shifts from adding isolated features to building a **complete, fast, end-to-end spectral photography ecosystem** — covering **Infrared (550–850 nm), Aerochrome / 80A, SuperBlue, Monochrome Sensors, and Ultraviolet (320–400 nm)** — from fast culling to multi-device storage sync and a focused mobile companion.

### Recently Landed on `ir` (Dec 23–24, 2026 — ahead of Q1 schedule)

- **Performance Pack & Full `wgpu` AI Masking (`e7f404c8f`, `b3c69e55b`, `c4f14d739`, `a98611dfa`):** GPU tile noise model (`nrcj.wgsl`), GPU `highlight_clip` white balance (`map.wgsl`), faster AI mask guided filter, lazy IR panel work, and **full `BEN2` matting + `EoMT` panoptic segmentation running natively on `wgpu`** (Metal / Vulkan / DX12).
- **Keyword-Driven Edit Section Auto-Opening (`#4`, `7400653ae`):** selecting a photo tagged with filter keywords (`590nm`, `aerochrome`, `superblue`, `irmono`, `debayer`, or custom aliases in `Settings ▸ IR Keywords`) automatically opens the corresponding IR Edit workspace.
- **Canonical Upstream Fork Guard CI (`#5`, `a2aa864c0`):** `ir-ci.yml` compares the fork directly against canonical `upstream/main`.
- **Behringer X-Touch Mini Mode-Aware V2 (`irchrome/controller`, `48e102ec0`, ready to merge):** 5-mode IR workflow with hardware-icon bottom row, AI masks, and fullscreen-safe switching.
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

### Q1 2027 (Jan–Mar) — `v0.23-ir` (`beta.3`) → `v0.24-ir`: IR Culling, Controllers, Upstream `v0.24` & UV R&D

- **[Done on `ir` → ship in `beta.3`] Performance Pack & Full `wgpu` AI Masking:** GPU tile noise model, GPU `highlight_clip` WB, fast AI mask guided filter, lazy IR panels, and full `wgpu` `BEN2` + `EoMT` inference (`e7f404c8f..a98611dfa`), plus keyword-driven IR Edit section opening (`#4`).
- **[P0] Quick Culling Preview Look (IR Culling MVP):** fast non-destructive live preview look in Grid/Loupe (`720nm Swap`, `Aerochrome E-6`, `SuperBlue`, `IR-Mono`) so photographers cull by real IR colour instead of magenta camera JPEGs, paired with raw per-channel IR highlight clipping warnings and keyboard/controller culling shortcuts.
- **[P0] Multi-Controller Architecture (X-Touch Mini V2 merge + TourBox Elite):** land the built X-Touch Mini Mode-Aware V2 (`48e102ec0`), refactor `crates/ir-controller` into a clean device/profile layer with Preferences UI, and add **TourBox Elite** support (USB-C / BLE + haptic dial steps + IR/culling bindings).
- **[P1] Upstream `v0.24.0` Sync & `beta.3` Release:** rebase the `ir` stack onto upstream `v0.24.0` (released late Dec 2026) and ship macOS / Windows / Linux builds with the new `wgpu` AI speedups and keyword routing.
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
