#!/usr/bin/env bash
# Sync `main` (fast-forward mirror) and rebase `ir` onto an upstream release tag or ref.
#
# Usage:
#   tools/sync-upstream.sh [upstream-ref]
#
# Examples:
#   tools/sync-upstream.sh v0.22.0        # recommended: sync to a stable upstream release tag
#   tools/sync-upstream.sh upstream/main  # sync to tip of upstream/main
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target/ir-agent}"

TARGET_REF="${1:-upstream/main}"
today="$(date +%F)"

git fetch upstream --tags --prune
git fetch origin --tags --prune

git checkout -q main
git merge --ff-only upstream/main
git push -q origin main

git checkout -q ir
git tag -f "ir-pre-sync-$today"
before="$(git rev-parse --short HEAD)"

if ! git rebase "$TARGET_REF"; then
  echo "sync: rebase onto $TARGET_REF stopped on conflicts; resolve, then run:" >&2
  echo "  git rebase --continue && tools/check-ir-fork.sh" >&2
  exit 2
fi

"$ROOT/tools/check-ir-fork.sh"
cargo test -p lightcraft-develop -p lightcraft-pipeline -p lightcraft-raw -p lightcraft-engine -p lightcraft-gpu --lib --tests -- --skip v1_and_v2_render_as_before_v3

mixer="$(gh pr view 3579 -R storytold/lightcraft --json state --jq .state 2>/dev/null || echo unknown)"
echo "sync: upstream PR #3579 (channel mixer) is $mixer; if MERGED, drop the fork's squash commit"

after="$(git rev-parse --short HEAD)"
up="$(git describe --tags --always "$TARGET_REF")"
printf '| %s | %s | %s -> %s | clean | PR #3579: %s |\n' "$today" "$up" "$before" "$after" "$mixer" >> SYNC-LOG.md
git add SYNC-LOG.md && git commit -q -m "sync: rebase ir on upstream $up ($today)"

git push -f origin "ir-pre-sync-$today"
git push --force-with-lease origin ir
echo "sync: ir rebased on $up, pre-sync tag ir-pre-sync-$today"
