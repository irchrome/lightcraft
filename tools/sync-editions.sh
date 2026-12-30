#!/usr/bin/env bash
# Rebase edition leaf branches (`mono`, `aerochrome`, `superblue`, `uv`) onto the generic spine `ir`
# and update `spine_base` in each branch's `edition.toml`.
#
# Usage:
#   tools/sync-editions.sh [--spine ir] [--dry-run] [branch...]
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SPINE="ir"
DRY_RUN=0
BRANCHES=()

while [[ $# -gt 0 ]]; do
  case "$1" in
    --spine) SPINE="$2"; shift 2 ;;
    --dry-run) DRY_RUN=1; shift ;;
    -h | --help) sed -n '2,6p' "$0"; exit 0 ;;
    *) BRANCHES+=("$1"); shift ;;
  esac
done

if [[ ${#BRANCHES[@]} -eq 0 ]]; then
  BRANCHES=(mono aerochrome superblue uv)
fi

expected_edition() {
  case "$1" in
    mono) echo "mono" ;;
    aerochrome) echo "irchrome" ;;
    superblue) echo "super-blue" ;;
    uv) echo "uv" ;;
    *) echo "" ;;
  esac
}

find_worktree() {
  local target="refs/heads/$1"
  git -C "$ROOT" worktree list --porcelain | awk -v tgt="$target" '
    /^worktree / { wt = substr($0, 10) }
    /^branch /   { if (substr($0, 8) == tgt) { print wt; exit } }
  '
}

read_toml_key() {
  local file="$1" key="$2"
  [[ -f "$file" ]] || return 0
  awk -F'=' -v k="$key" '
    $1 ~ "^[[:space:]]*" k "[[:space:]]*$" {
      v = $2
      sub(/#.*/, "", v)
      gsub(/^[[:space:]]*"|"[[:space:]]*$/, "", v)
      print v
      exit
    }
  ' "$file"
}

SPINE_SHA="$(git -C "$ROOT" rev-parse --verify "${SPINE}^{commit}")"
SHORT_SPINE="${SPINE_SHA:0:9}"
echo "==> Spine '${SPINE}' is at ${SHORT_SPINE} (${SPINE_SHA})"

for branch in "${BRANCHES[@]}"; do
  if ! git -C "$ROOT" rev-parse --verify --quiet "refs/heads/${branch}" >/dev/null; then
    echo "SKIP ${branch} (local branch does not exist)"
    continue
  fi

  expected="$(expected_edition "$branch")"
  wt="$(find_worktree "$branch" || true)"
  temp_wt=""
  if [[ -z "$wt" ]]; then
    temp_wt="$(mktemp -d "${TMPDIR:-/tmp}/lc-sync-${branch}-XXXXXX")"
    git -C "$ROOT" worktree add "$temp_wt" "$branch" >/dev/null
    wt="$temp_wt"
  fi

  cleanup_temp() {
    if [[ -n "$temp_wt" ]]; then
      git -C "$ROOT" worktree remove --force "$temp_wt" >/dev/null 2>&1 || true
    fi
  }

  if [[ -n "$(git -C "$wt" status --porcelain)" ]]; then
    cleanup_temp
    echo "error: worktree for '${branch}' (${wt}) has uncommitted changes" >&2
    exit 1
  fi

  toml="${wt}/edition.toml"
  ed="$(read_toml_key "$toml" "edition")"
  spine_base="$(read_toml_key "$toml" "spine_base")"
  ed="${ed:-$expected}"
  if [[ -z "$ed" ]]; then
    cleanup_temp
    echo "error: missing edition.toml on ${branch}" >&2
    exit 1
  fi
  if [[ -n "$expected" && "$ed" != "$expected" ]]; then
    cleanup_temp
    echo "error: branch '${branch}' has edition='${ed}' in ${toml}, expected '${expected}'" >&2
    exit 1
  fi

  base=""
  if [[ -n "$spine_base" ]] && git -C "$wt" rev-parse --verify --quiet "${spine_base}^{commit}" >/dev/null; then
    base="$(git -C "$wt" rev-parse "${spine_base}^{commit}")"
  else
    base="$(git -C "$wt" merge-base "$SPINE_SHA" HEAD)"
  fi

  head_sha="$(git -C "$wt" rev-parse HEAD)"
  if git -C "$wt" merge-base --is-ancestor "$SPINE_SHA" HEAD && [[ "$spine_base" == "$SPINE_SHA" ]]; then
    echo "OK   ${branch} (${ed}) already up to date with ${SPINE} (${SHORT_SPINE}) at ${head_sha:0:9}"
    cleanup_temp
    continue
  fi

  echo "SYNC ${branch} (${ed}): base=${base:0:9} -> ${SPINE}=${SHORT_SPINE} [wt=${wt}]"
  if [[ "$DRY_RUN" = 1 ]]; then
    cleanup_temp
    continue
  fi

  if ! git -C "$wt" merge-base --is-ancestor "$SPINE_SHA" HEAD; then
    if ! git -C "$wt" rebase --onto "$SPINE_SHA" "$base"; then
      echo "error: rebase conflict on '${branch}' in ${wt}; resolve or run 'git -C \"${wt}\" rebase --abort'" >&2
      cleanup_temp
      exit 1
    fi
  fi

  cat >"$toml" <<EOF
# Compile-time edition pin for this branch. Do not merge this file back to \`ir\`.
edition = "${ed}"
spine_base = "${SPINE_SHA}"
EOF

  if [[ -n "$(git -C "$wt" status --porcelain edition.toml)" ]]; then
    git -C "$wt" add edition.toml
    new_head="$(git -C "$wt" rev-parse HEAD)"
    head_msg="$(git -C "$wt" log -1 --format=%s)"
    if [[ "$new_head" != "$SPINE_SHA" && "$head_msg" == chore\(edition\):* ]]; then
      git -C "$wt" commit --amend --no-edit >/dev/null
    else
      git -C "$wt" commit -m "chore(edition): pin ${branch} (${ed}) onto ${SPINE} ${SHORT_SPINE}" >/dev/null
    fi
  fi

  final_ed="$(read_toml_key "$toml" "edition")"
  final_base="$(read_toml_key "$toml" "spine_base")"
  if [[ "$final_ed" != "$ed" || "$final_base" != "$SPINE_SHA" ]]; then
    cleanup_temp
    echo "error: post-sync edition.toml verification failed on ${branch}" >&2
    exit 1
  fi
  final_sha="$(git -C "$wt" rev-parse --short HEAD)"
  echo "DONE ${branch} (${ed}) now at ${final_sha} (spine_base=${SHORT_SPINE})"
  cleanup_temp
done
