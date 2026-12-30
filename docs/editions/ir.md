# LightCraft IR & BWIR + False Color (`ir`, `bwir-color`) — Status and Backlog

Branch: `ir` (base commit `1ab9dc9e4`, local only).

## Edition Identity & Library Isolation

| Edition | `LIGHTCRAFT_IR_FLAVOR` | Library marker (`lightcraft-library.json`) | Fine WB window |
|---|---|---|---|
| Master `LightCraft IR` | `ir` | `{"schema": 1, "edition": "ir"}` | Per workspace |
| `BWIR + False Color` | `bwir-color` (aliases `bwir`, `false-color`) | `{"schema": 1, "edition": "bwir-color"}` | `±40 / ±20` (False Color) |

Each edition stores UI settings and recent library history separately under `editions/edition-<edition>/ui.json` and enforces one open desktop editor per user (`~/.lightcraft-desktop.lock`, exit code `3`).

## Current Status (Stages A–E Completed)

- **Single-desktop lock & edition ownership (`IR-02`, `IR-05`):** refuses parallel launches across all participating editions before opening settings, catalogs, or GPU; rejects foreign, untagged, corrupt, newer-schema, or stale (`capture_group`) library markers before taking `catalog.lock`; includes `--launch-original` wrapper for legacy upstream binaries.
- **Edition guardrails, resets & fingerprints (`IR-06`, `IR-07`):** unified `IrEdition` matrix, orthogonal 4-action reset contract, `notice:irHiddenAdjustments`, and `app.irVersion` / `library.info["irBuild"]`.
- **Anchored fine IR WB (`IR-08`):** `wb.ir_anchor`, log-uniform fine trim around an anchor with separate `Clear Offset`, `Reset Base`, and `Set Current as Base`.
- **Dual `BWIR + False Color` versions (`IR-13`):** `New Virtual Copy` buttons in `IR-FALSE-COLOR` and `IR-MONO`, active channel weights readout in `IR-MONO`, independent per-copy WB window state, and pure-mono rejection guard. Verified on `590 nm`, `720 nm`, and `742 nm` RAWs (`5/5` exact bytes on reopen and sibling independence).
- **Pre-WB channel clipping & selection lists (`IR-15`):** `photo.channelClip`, `info:channelClip`, `notice:irFcChannelClip` / `notice:irMonoChannelClip`, and `library.exportSelectionList` / `importSelectionList` transferring selected file lists with zero foreign `DevelopSettings`.
- **Global IR mix strength & luminance preservation (`IR-17`):** CPU/GPU (`dx12`) parity within `1 LSB`; LF-normalized exporter parity with `ir-profiles-hub` (`62` accepted mixes, `102` skipped).
- **Dual grey pickers & `lcir:` XMP (`IR-18`):** `develop.wbPick` (`preMixSource`) and `develop.mixerNeutralPick` (`postWbMixer`), plus `photo.{set,preview,write,import}IrXmp` preserving foreign `dc:` / `crs:` tags and excluding metadata from render hashes.
- **`.cube` 3D LUT fidelity audit (`IR-23`):** refuses export without `acknowledgeLimitations: true` when non-LUT operations are active.
- **Regression invariance (`IR-01`):** `5/5` Stage E vs Stage D pairs match byte-for-byte (`OKLab ΔE max = 0.00000000`).

## Backlog (Ordered by Priority)

1. **P0 — Quick Culling Preview Look:** fast non-destructive live preview look in Grid/Loupe (`720nm Swap`, `Aerochrome`, `SuperBlue`, `IR-Mono`) with controller culling shortcuts.
2. **P0 — Controller Integration:** merge Mode-Aware V2 `Behringer X-Touch Mini` support, add controller profiles in Preferences, and integrate `TourBox Elite`.
3. **P1 — Untagged Legacy Library Copy-Migration:** explicit copy-and-verify migration tool for pre-marker catalogs (never mutating the original folder in place).
4. **P1 — Localization (`ru.json` and remaining locales):** translate the 76 newly added fork `tr("...")` strings from Stages `IR-05`–`IR-23` (deferred per repository English-first rule).
5. **P1 — `550 nm` / `720 nm` & Built-in `720 nm` RAW Validation (`IR-13`):** verify `550 nm` and `720 nm` `BWIR + False Color` series once available on this machine, plus additional `720 nm` camera coverage and `ExpoDisc` frames.
6. **P1 — Release Qualification:** installers, shortcuts, file associations, macOS and Linux verification, and live GPU-loss relaunch testing.
7. **P2 — `Gamut Widening` & `Post-Swap Hue` (`IR-17`):** evaluate separately on field RAWs after resolving source recipe reconciliation items.
8. **P2 — Filter Selector UI (`IR-24`):** optional UI layered over the verified, non-auto-applying goal-to-filter contract.
9. **P2 — Open BYO Storage Sync:** S3 / R2 / WebDAV / NAS sync protocol for catalog, smart proxies, and develop settings.
10. **P3 — Manual IR Lens Hotspot Removal:** blocked until summer sunny `f/8–f/16` reference captures are available.
