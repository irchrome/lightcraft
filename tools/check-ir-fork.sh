#!/usr/bin/env bash
# Fork Guard preflight check for LightCraft IR (`irchrome/lightcraft`).
# Verifies clean-room file rules, edition.toml spine invariant, upstream file/version
# invariants from IR-FORK.md, rustfmt, and xtask structural gates (`layers`, `roots`, `assets`, `parity`).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
export PATH="$HOME/.cargo/bin:$PATH"

echo "==> [1/5] Checking tracked files against clean-room & private-data rules..."
bad_files="$(git ls-files | grep -Ei '^ir-private/|\.(dcp|cube|orf|raf|nef|cr2|cr3|arw|dng|rw2|pef)$' || true)"
if [[ -n "$bad_files" ]]; then
  echo "error: forbidden private or raw/profile files tracked in git:" >&2
  echo "$bad_files" >&2
  exit 1
fi

echo "==> [2/5] Checking edition.toml manifest and spine invariant..."
if [[ ! -f "$ROOT/edition.toml" ]]; then
  echo "error: missing root edition.toml manifest" >&2
  exit 1
fi
edition_val="$(awk -F'=' '/^[[:space:]]*edition[[:space:]]*=/{v=$2; sub(/#.*/, "", v); gsub(/^[[:space:]]*"|"[[:space:]]*$/, "", v); print v; exit}' "$ROOT/edition.toml")"
case "$edition_val" in
  ir | mono | bwir-color | irchrome | super-blue | uv | alpha) ;;
  *)
    echo "error: edition.toml has invalid or missing edition value: '${edition_val}'" >&2
    exit 1
    ;;
esac
current_branch="$(git symbolic-ref --short HEAD 2>/dev/null || echo "")"
if [[ "$current_branch" == "ir" || "${GITHUB_BASE_REF:-}" == "ir" || "${GITHUB_REF_NAME:-}" == "ir" ]]; then
  if [[ "$edition_val" != "ir" ]]; then
    echo "error: spine branch 'ir' must keep edition = \"ir\" in edition.toml (found '${edition_val}')" >&2
    exit 1
  fi
fi

BASE_REF=""
for candidate in upstream/main origin/main main; do
  if git rev-parse --verify --quiet "$candidate" >/dev/null; then
    BASE_REF="$(git merge-base HEAD "$candidate" || true)"
    [[ -n "$BASE_REF" ]] && break
  fi
done

if [[ -n "$BASE_REF" ]]; then
  echo "==> [3/5] Checking forbidden upstream files & version constants against base ${BASE_REF:0:9}..."
  forbidden_paths=(
    "AGENTS.md"
    "ROADMAP.md"
    "docs/gaps.md"
    "docs/parity-checklist.md"
    "docs/whats-new.md"
  )
  changed_forbidden="$(git diff --name-only "$BASE_REF"...HEAD -- "${forbidden_paths[@]}" || true)"
  if [[ -n "$changed_forbidden" ]]; then
    echo "error: fork modified upstream-owned files forbidden by IR-FORK.md:" >&2
    echo "$changed_forbidden" >&2
    exit 1
  fi

  version_bumps="$(git diff -U0 "$BASE_REF"...HEAD -- crates/ | grep -E '^[+-].*(RENDER_CACHE_VERSION|LOOK_VERSION|Process::LATEST)' || true)"
  if [[ -n "$version_bumps" ]]; then
    echo "error: fork modified upstream cache/process version constants forbidden by IR-FORK.md:" >&2
    echo "$version_bumps" >&2
    exit 1
  fi
else
  echo "==> [3/5] Base branch not available in shallow checkout; skipping base diff check."
fi

echo "==> [4/5] Checking rustfmt..."
cargo fmt --all -- --check

echo "==> [5/5] Running xtask structural gates (layers, roots, assets, parity)..."
cargo xtask layers
cargo xtask roots
cargo xtask assets
cargo xtask parity

echo "==> Fork Guard passed (edition=${edition_val})."
