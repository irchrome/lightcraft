# Orca Pipeline #15 — `Planner → Builder → Tester → Reviewer` (`lightcraft-ir`)

4-stage isolated `git worktree` pipeline branched from `ir` (never from `main`, never touching `MONO-rebuild`).

## Stages
1. **Planner:** Reads `IR-FORK.md`, `AGENTS.md`, and the target GitHub Project #1/#2 item. Outputs a scoped plan without touching forbidden upstream files (`AGENTS.md`, `ROADMAP.md`, `docs/gaps.md`, `docs/parity-checklist.md`, `docs/whats-new.md`, `RENDER_CACHE_VERSION`, `LOOK_VERSION`, `Process::LATEST`).
2. **Rust Builder:** Works inside a dedicated `orca worktree` branch `feat/<slug>` from `ir`. Keeps new IR logic in fork-owned modules/crates.
3. **Tester:** Runs `tools/orca-pipeline-15/preflight.py`, `bash tools/check-ir-fork.sh`, and `cargo xtask ci --quick` (on macOS aarch64: `-- --skip v1_and_v2_render_as_before_v3` per `IR-FORK.md`). On M4 Mac, optional bundle verification via `tools/install-macos-app.sh --flavor alpha`.
4. **Clean-Room Reviewer (cross-family model):** Audits the diff strictly for clean-room compliance (0 `.dcp`, `.cube`, third-party trademarks, or private RAWs) and minimal upstream diff before opening/marking the PR ready for human merge.
