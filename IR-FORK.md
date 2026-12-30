# IR-FORK.md — Fork Layer (read with upstream `AGENTS.md`)

Repository: `irchrome/lightcraft` (fork of `storytold/lightcraft`). **In git; commits allowed** (one committing agent per worktree). Private planning, owner decisions, and spike reports live in the unified IR hub (`~/Documents/ir-profiles-hub/projects/lightcraft/`). Agent roster: [`docs/HEROES-ROSTER.md`](docs/HEROES-ROSTER.md) (keep out of upstream `AGENTS.md` to avoid sync conflicts).

Detailed inventory of the fork features and touched upstream files: read [`docs/IR-FORK-INVENTORY.md`](docs/IR-FORK-INVENTORY.md) before rebasing or touching fork modules.

## Branch & Standalone Multi-Edition Architecture

- **`main` (protected upstream mirror):** fast-forward only (`git merge --ff-only upstream/main`). Never commit fork code to `main`.
- **`ir` (generic product spine):** carries shared generic functionality, upstream syncs, and stabilized schema/modules for all editions guarded strictly by `IrEdition`. Keeps root `edition.toml` pinned to `edition = "ir"` (enforced by `tools/check-ir-fork.sh`). Within an upstream release epoch, generic changes and stabilized edition modules land on `ir`; `ir` is force-pushed (`--force-with-lease`) only during planned upstream release migrations (with `ir-pre-sync-<date>` backup tags).
- **Edition branches (`mono`, `aerochrome`, `superblue`, `uv`):** sit directly atop `ir` with a pinned root `edition.toml` (`edition = "<slug>"` + `spine_base = "<ir-sha>"`). Edition-specific development happens on the edition branch, and plain `cargo build --release -p lightcraft` inside any edition worktree automatically produces a compile-time locked standalone binary with its own icon, PE metadata, app ID, `UPDATE_APP` asset stem, and isolated UI/commands — with zero runtime environment variables required. Propagate new generic commits from `ir` onto all edition branches with `tools/sync-editions.ps1` (Windows) or `tools/sync-editions.sh` (macOS/Linux).
- **Lockstep multi-edition releases:** every edition ships under one shared GitHub Release tag with distinct asset stems (`lightcraft-ir-*`, `lightcraft-mono-*`, `lightcraft-irchrome-*`, `lightcraft-superblue-*`, `lightcraft-uv-*`) so each edition's built-in updater (`craft-update`) tracks its own asset cleanly:
  - `ir` (master): `LightCraft IR` (`LightCraft-IR.exe`) · `art.irchrome.lightcraft-ir` · port `18720`
  - `mono`: `LightCraft Mono` (`LightCraft-Mono.exe`) · `art.irchrome.lightcraft-mono` (Silver `MONO`) · port `18724`
  - `irchrome` (branch `aerochrome`): `LightCraft IRChrome` (`LightCraft-IRChrome.exe`) · `art.irchrome.lightcraft-irchrome` (Coral `CHR`) · port `18723`
  - `super-blue` (branch `superblue`): `LightCraft SuperBlue` (`LightCraft-SuperBlue.exe`) · `art.irchrome.lightcraft-superblue` (Cobalt `SB`) · port `18722`
  - `uv` (branch `uv`): `LightCraft UV` (`LightCraft-UV.exe`) · `art.irchrome.lightcraft-uv` (Ultraviolet `UV`) · port `18725`
  - `alpha` / `sam`: side-by-side test builds (`LightCraft IR 0.24 Alpha`, `LightCraft SAM` · port `18721`)

## Standing Rules on Top of Upstream

- **Raw processing order:** camera colour under IR and foliage-balanced WB come first; channel swap, mixer, and looks come after. Never demo a swap on a file with unverified WB (owner rule, 2026-10-31).
- **Unified IR hub SSOT:** clean-room IR mix catalog (`crates/pipeline/src/ir_mix_catalog.rs`, `crates/pipeline/assets/ir_mix_catalog.json`) and `tests/corpus-manifests/raws.sha256` are synced from `~/Documents/ir-profiles-hub/` via `python3 ~/Documents/ir-profiles-hub/exporters/ir_hub.py sync lightcraft`. Do not hand-edit those generated files; `ir-hub.lock.json` tracks the hub commit and SHA-256 checksums.
- **Minimal upstream diff:** keep new IR code in fork-owned modules/crates. Unavoidable upstream edits: `xtask/src/layers.rs` (1 row per crate), `crates/ui-egui/locales/*.json` (keys at end). **Never edit** upstream `AGENTS.md`, `docs/parity-checklist.md`, `docs/whats-new.md`, `docs/gaps.md`, `ROADMAP.md`, nor bump `RENDER_CACHE_VERSION`, `LOOK_VERSION`, catalog `VERSION`, or `Process::LATEST` (enforced by `tools/check-ir-fork.sh` and `ir-ci.yml`).
- **Clean room & private data:** no `.dcp`, `.cube`, Adobe profiles/matrices, raw files, or `ir-private/` in git (enforced by `tools/git-hooks/` pre-commit and CI). Reading third-party DCP matrices locally is allowed (owner decision 2026-11-01), output stays outside git. Raw test corpus lives in `~/Documents/_IR-raw-corpus/` (sha256 manifests in `tests/corpus-manifests/`). Local LibRaw (`~/Documents/_vendor/LibRaw`, LGPL) never enters git.
- **Never upstream:** Olympus 12-bit ORF decoder (`ir_olympus12.rs`, provenance disputed upstream).
- **Known macOS aarch64 upstream test failure:** skip `tests_light::v1_and_v2_render_as_before_v3` locally (`-- --skip v1_and_v2_render_as_before_v3`).
- **Sync:** release-epoch migrations via `tools/sync-upstream.sh [upstream-ref]`; tag `ir-pre-sync-<date>` before rebase; `tools/check-ir-fork.sh` + core tests after; push `ir` with `--force-with-lease` only; log every sync in `SYNC-LOG.md`.
- **Build & run:**
  - `CARGO_TARGET_DIR=target/ir-agent cargo build --release -p lightcraft -p lightcraft-cli --features lightcraft/nikon-he,lightcraft-cli/nikon-he` (omit `--features` on machines without LibRaw).
  - **Personal owner builds (macOS & Windows) MUST include `--features lightcraft/nikon-he,lightcraft-cli/nikon-he`** against local `~/Documents/_vendor/LibRaw` (`%USERPROFILE%\Documents\_vendor\LibRaw`, built on Windows with `nmake -f Makefile.msvc` producing `lib\libraw_static.lib` with matching `/MD` CRT; omit `-C target-feature=+crt-static` unless LibRaw is also built with `/MT`). **Public releases** (GitHub Releases DMG / Windows portable zip) MUST stay pure-Rust without `nikon-he` (never distribute LGPL LibRaw).
  - Windows multi-edition local or public builds: `powershell -NoProfile -ExecutionPolicy Bypass -File tools\package-windows-edition.ps1 -Edition <auto|all|ir|mono|bwir-color|irchrome|super-blue|uv> [-PublicRelease]`.
  - macOS app / edition bundle / public DMG: `tools/install-macos-app.sh [--flavor auto|alpha|ir|mono|bwir-color|irchrome|super-blue|uv|sam]`.
  - Linux `.deb` & `.rpm` packages (`nfpm`): `tools/package-linux-ir.sh [--flavor auto|ir|mono|bwir-color|irchrome|super-blue|uv|alpha] [--formats "deb rpm"]`.
  - Sync generic `ir` commits onto edition branches: `tools/sync-editions.ps1` / `tools/sync-editions.sh`.
  - Keep `SDKROOT` pointing to macOS 26.5 SDK in `~/.cargo/config.toml` (27.0 SDK breaks linker on macOS 26.6).
  - Desktop control port: `18720..18724` per flavor (never default `7980`).
  - Desktop pilot: install editions side by side and run one editor per user at a time. Use the same launch guard for every flavor and the Stable `--launch-original` shortcut for upstream. Keep library locks. Serialize desktop smoke runs on a shared account. Isolated CLI tests can run in parallel.
  - Native libraries belong to one stable edition. Preserve `lightcraft-library.json` on moves and backups. Within an edition, the photographer can create and open any number of series libraries. Never adopt an unmarked catalog automatically. Check folder and snapshot paths, recent libraries, CLI, switching and direct startup. Use `bwir-color` for BWIR + False Color. The legacy `ir-mono` alias belongs to MONO.
- **Language:** code, commits, and repo docs in English; owner reports in Russian (in IR vault).
- **Shared Backlog & Coordinator (GitHub Project #1):** every task taken, discovered, or agreed in an agent console MUST be recorded in [GitHub Project #1](https://github.com/users/irchrome/projects/1) (as a clean-room Draft Issue in private Project #1 since public Issues remain disabled here) with a Russian translation appended at the bottom (`### Перевод на русский`); backlog triage and status sync are managed by the Coordinator (Nameless `/nameless` alongside Coaxmetal & Fell; dedicated hero evaluation tracked in `irchrome/IR-vault#9`).

## Once Per Clone (Hooks, Merge Driver & Upstream Safety)

`merge=keepfork` keeps the fork's `README.md` during rebase (do not use `merge=ours`).

```bash
cd ~/Documents/lightcraft-ir
git config core.hooksPath tools/git-hooks
git config merge.keepfork.driver 'cp -f %B %A'
git config rerere.enabled true
git remote set-url --push upstream DISABLED
```
