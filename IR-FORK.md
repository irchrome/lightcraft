# IR-FORK.md — Fork Layer (read with upstream `AGENTS.md`)

Repository: `irchrome/lightcraft` (fork of `storytold/lightcraft`). **In git; commits allowed** (one committing agent per worktree). Private planning, owner decisions, and spike reports live in the unified IR hub (`~/Documents/ir-profiles-hub/projects/lightcraft/`). Agent roster: [`docs/HEROES-ROSTER.md`](docs/HEROES-ROSTER.md) (keep out of upstream `AGENTS.md` to avoid sync conflicts).

Detailed inventory of the fork features and touched upstream files: read [`docs/IR-FORK-INVENTORY.md`](docs/IR-FORK-INVENTORY.md) before rebasing or touching fork modules.

## Branch & Test-App Architecture

- **`main` (protected upstream mirror):** fast-forward only (`git merge --ff-only upstream/main`). Never commit fork code to `main`.
- **`ir` (protected product default branch):** carries the clean IR patch stack on top of the current upstream release epoch (e.g. `v0.24.0`). Within an upstream release epoch, feature tracks land into `ir` via linear Pull Requests (squash or rebase merge) gated by `IR Fork CI`; `ir` is force-pushed (`--force-with-lease`) only during planned upstream release migrations (with `ir-pre-sync-<date>` backup tags).
- **Feature tracks (`feat/*` on GitHub, `irchrome/*` local Orca worktrees):** short-lived or parallel feature branches (`feat/sam`, `feat/super-blue`, `feat/irchrome`, `feat/mono`) branched from `ir` and automatically deleted on GitHub after PR merge.
- **Side-by-side visually distinct macOS test builds (`tools/install-macos-app.sh`) & Alpha isolation:** running `tools/install-macos-app.sh` auto-detects the branch/`FORK_VERSION`/worktree flavor and **never overwrites `/Applications/LightCraft IR.app`** unless on `ir` with a non-alpha `FORK_VERSION` (or `--flavor ir` is passed explicitly). `0.24.0-ir.1-alpha.1` (`alpha` flavor) installs to `/Applications/LightCraft IR 0.24 Alpha.app` (`art.irchrome.lightcraft-ir-alpha`) with an amber badge and isolates `Settings/` and `Library/` under `~/Library/Application Support/LightCraft IR 0.24 Alpha/` (`%APPDATA%\LightCraft IR 0.24 Alpha` on Windows, `~/.local/share/lightcraft-ir-alpha` on Linux) so existing stable catalogs are untouched:
  - `alpha`: `/Applications/LightCraft IR 0.24 Alpha.app` · `art.irchrome.lightcraft-ir-alpha` (Amber `0.24α`)
  - `ir` (master): `/Applications/LightCraft IR.app` · `art.irchrome.lightcraft-ir` · port `18720`
  - `sam`: `/Applications/LightCraft SAM.app` · `art.irchrome.lightcraft-sam` (Emerald `SAM`) · port `18721`
  - `super-blue`: `/Applications/LightCraft SuperBlue.app` · `art.irchrome.lightcraft-superblue` (Cobalt `SB`) · port `18722`
  - `irchrome`: `/Applications/LightCraft IRChrome.app` · `art.irchrome.lightcraft-irchrome` (Coral `CHR`) · port `18723`
  - `mono`: `/Applications/LightCraft Mono.app` · `art.irchrome.lightcraft-mono` (Silver `MONO`) · port `18724`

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
  - macOS app / flavor test bundle / public DMG: `tools/install-macos-app.sh [--flavor auto|alpha|ir|sam|super-blue|irchrome|mono]`.
  - Linux `.deb` & `.rpm` packages (`nfpm`): `tools/package-linux-ir.sh [--flavor auto|alpha|ir] [--formats "deb rpm"]`.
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
