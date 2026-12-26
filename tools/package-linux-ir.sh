#!/usr/bin/env bash
# Build and package LightCraft IR for Linux as .deb and .rpm (pure-Rust build, side-by-side safe).
#
# Usage:
#   tools/package-linux-ir.sh [--flavor <auto|alpha|ir>] [--formats "deb rpm"]
#                             [--skip-build] [--binary-dir PATH]
#
# Flavors:
#   alpha  -> package `lightcraft-ir-alpha`, bins `lightcraft-ir-alpha` / `lightcraft-ir-alpha-cli`,
#             app id `art.irchrome.lightcraft-ir-alpha` (isolated `~/.local/share/lightcraft-ir-alpha`)
#   ir     -> package `lightcraft-ir`, bins `lightcraft-ir` / `lightcraft-ir-cli`,
#             app id `art.irchrome.lightcraft-ir`
#
# Needs: cargo, strip (optional), nfpm (https://nfpm.goreleaser.com).
# Build on Ubuntu 22.04 (glibc 2.35) or older-glibc host for wide distro compatibility.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
DIST="${DIST:-$ROOT/dist/release}"
mkdir -p "$DIST"

FLAVOR_ARG="${LIGHTCRAFT_IR_FLAVOR:-auto}"
FORMATS="deb rpm"
SKIP_BUILD=0
BINARY_DIR=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --flavor) FLAVOR_ARG="$2"; shift 2 ;;
    --formats) FORMATS="$2"; shift 2 ;;
    --skip-build) SKIP_BUILD=1; shift ;;
    --binary-dir) BINARY_DIR="$2"; SKIP_BUILD=1; shift 2 ;;
    -h | --help) sed -n '2,18p' "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done

detect_flavor() {
  local raw
  raw="$(printf '%s' "$1" | tr '[:upper:]' '[:lower:]')"
  if [[ "$raw" != "auto" && -n "$raw" ]]; then
    case "$raw" in
      alpha | 0.24-alpha | 0.24.0-ir.1-alpha.1 | 0.23-alpha | 0.23.0-ir.1-alpha.1 | lightcraft-ir-alpha) echo "alpha" ;;
      ir | master | main) echo "ir" ;;
      *) echo "error: unsupported Linux package flavor '$1' (use alpha or ir)" >&2; exit 2 ;;
    esac
    return
  fi
  local branch fork_ver
  branch="$(git -C "$ROOT" symbolic-ref --short HEAD 2>/dev/null || echo "")"
  fork_ver="$(awk -F'"' '/pub const FORK_VERSION/{print $2; exit}' "$ROOT/crates/ui-egui/src/ir_fork.rs" 2>/dev/null || true)"
  if [[ "$branch" == sync/* || "$fork_ver" == *-alpha* ]]; then
    echo "alpha"
  else
    echo "ir"
  fi
}

FLAVOR="$(detect_flavor "$FLAVOR_ARG")"
ARCH="${CROSS_ARCH:-$(uname -m)}"
case "$ARCH" in
  x86_64) DEB_ARCH="amd64" ;;
  aarch64 | arm64) ARCH="aarch64"; DEB_ARCH="arm64" ;;
  *) echo "error: unsupported Linux architecture '$ARCH'" >&2; exit 2 ;;
esac

FORK_VER="$(awk -F'"' '/pub const FORK_VERSION/{print $2; exit}' "$ROOT/crates/ui-egui/src/ir_fork.rs" 2>/dev/null || true)"
WORKSPACE_VER="$(awk '
  /^\[/ { in_pkg = ($0 == "[workspace.package]"); next }
  in_pkg && $1 == "version" { gsub(/[" ]/, "", $3); print $3; exit }
' "$ROOT/Cargo.toml")"
IR_VERSION="${LIGHTCRAFT_IR_VERSION:-${FORK_VER:-${WORKSPACE_VER}-ir}}"
export LIGHTCRAFT_IR_VERSION="$IR_VERSION"
export LIGHTCRAFT_IR_FLAVOR="$FLAVOR"
export LIGHTCRAFT_BUILD_SHA="${LIGHTCRAFT_BUILD_SHA:-$(git -C "$ROOT" rev-parse HEAD 2>/dev/null || true)}"
export LIGHTCRAFT_BUILD_DATE="${LIGHTCRAFT_BUILD_DATE:-$(date -u +%Y-%m-%d)}"

if [[ "$FLAVOR" == "alpha" ]]; then
  PKG_NAME="lightcraft-ir-alpha"
  BIN_NAME="lightcraft-ir-alpha"
  CLI_NAME="lightcraft-ir-alpha-cli"
  APP_ID="art.irchrome.lightcraft-ir-alpha"
  APP_TITLE="LightCraft IR 0.24 Alpha"
else
  PKG_NAME="lightcraft-ir"
  BIN_NAME="lightcraft-ir"
  CLI_NAME="lightcraft-ir-cli"
  APP_ID="art.irchrome.lightcraft-ir"
  APP_TITLE="LightCraft IR"
fi

echo "==> Packaging ${APP_TITLE} (${PKG_NAME} ${IR_VERSION}) for Linux ${ARCH} [${FORMATS}]"

if [[ "$SKIP_BUILD" = 0 ]]; then
  if [[ -f "$ROOT/packaging/fonts.sh" ]]; then
    # shellcheck source=../packaging/env.sh
    . "$ROOT/packaging/env.sh"
    # shellcheck source=../packaging/fonts.sh
    . "$ROOT/packaging/fonts.sh"
    prepare_fonts
  fi
  (cd "$ROOT" && cargo build --release --locked -p lightcraft -p lightcraft-cli ${CROSS_TARGET:+--target "$CROSS_TARGET"})
fi

BIN="${BINARY_DIR:-$CARGO_TARGET_DIR/${CROSS_TARGET:+$CROSS_TARGET/}release}"
for req in lightcraft lightcraft-cli; do
  if [[ ! -x "$BIN/$req" ]]; then
    echo "error: expected binary missing at $BIN/$req" >&2
    exit 1
  fi
done

WORK="$CARGO_TARGET_DIR/linux-ir-package-${FLAVOR}"
STAGE="$WORK/root"
rm -rf "$WORK"

install -Dm755 "$BIN/lightcraft" "$STAGE/usr/bin/$BIN_NAME"
install -Dm755 "$BIN/lightcraft-cli" "$STAGE/usr/bin/$CLI_NAME"
"${CROSS_COMPILE:-}strip" "$STAGE/usr/bin/$BIN_NAME" "$STAGE/usr/bin/$CLI_NAME" 2>/dev/null || true

install -Dm644 "$ROOT/assets/app-icon/lightcraft-ir-256.png" "$STAGE/usr/share/icons/hicolor/256x256/apps/$APP_ID.png"
if [[ -f "$ROOT/assets/app-icon/lightcraft-ir-1024.png" ]]; then
  install -Dm644 "$ROOT/assets/app-icon/lightcraft-ir-1024.png" "$STAGE/usr/share/icons/hicolor/1024x1024/apps/$APP_ID.png"
fi

mkdir -p "$STAGE/usr/share/applications"
sed \
  -e "s|^Name=LightCraft$|Name=${APP_TITLE}|" \
  -e "s|^Exec=lightcraft |Exec=${BIN_NAME} |" \
  -e "s|^Icon=ai.storyteller.lightcraft$|Icon=${APP_ID}|" \
  -e "s|^StartupWMClass=ai.storyteller.lightcraft$|StartupWMClass=${APP_ID}|" \
  "$ROOT/packaging/linux/ai.storyteller.lightcraft.desktop" >"$STAGE/usr/share/applications/$APP_ID.desktop"

if [[ "$FLAVOR" == "alpha" ]]; then
  # Keep stable/0.22 MIME associations untouched in alpha packages.
  sed -i.bak '/^MimeType=/d' "$STAGE/usr/share/applications/$APP_ID.desktop"
  rm -f "$STAGE/usr/share/applications/$APP_ID.desktop.bak"
else
  install -Dm644 "$ROOT/packaging/linux/ai.storyteller.lightcraft.mime.xml" "$STAGE/usr/share/mime/packages/$APP_ID.xml"
fi

mkdir -p "$STAGE/usr/share/metainfo"
sed \
  -e "s|<id>ai.storyteller.lightcraft</id>|<id>${APP_ID}</id>|g" \
  -e "s|<name>LightCraft</name>|<name>${APP_TITLE}</name>|g" \
  -e "s|<launchable type=\"desktop-id\">ai.storyteller.lightcraft.desktop</launchable>|<launchable type=\"desktop-id\">${APP_ID}.desktop</launchable>|g" \
  -e "s|<icon type=\"stock\">ai.storyteller.lightcraft</icon>|<icon type=\"stock\">${APP_ID}</icon>|g" \
  -e "s|<binary>lightcraft</binary>|<binary>${BIN_NAME}</binary>|g" \
  -e "s|https://getartcraft.com/apps/lightcraft|https://github.com/irchrome/lightcraft|g" \
  -e "s|https://github.com/storytold/lightcraft/issues|https://github.com/irchrome/lightcraft/issues|g" \
  -e "s|https://github.com/storytold/lightcraft|https://github.com/irchrome/lightcraft|g" \
  -e "s/@VERSION@/$IR_VERSION/g" \
  -e "s/@DATE@/$LIGHTCRAFT_BUILD_DATE/g" \
  "$ROOT/packaging/linux/ai.storyteller.lightcraft.metainfo.xml.in" >"$STAGE/usr/share/metainfo/$APP_ID.metainfo.xml"

mkdir -p "$STAGE/usr/share/doc/$PKG_NAME"
for f in README.md LICENSE-MIT LICENSE-APACHE NOTICE IR-FORK.md; do
  [[ -f "$ROOT/$f" ]] && cp "$ROOT/$f" "$STAGE/usr/share/doc/$PKG_NAME/"
done
[[ -f "$ROOT/assets/fonts/OFL-Inter.txt" ]] && cp "$ROOT/assets/fonts/OFL-Inter.txt" "$STAGE/usr/share/doc/$PKG_NAME/"

if command -v desktop-file-validate >/dev/null 2>&1; then
  desktop-file-validate "$STAGE/usr/share/applications/$APP_ID.desktop"
fi

if ! command -v nfpm >/dev/null 2>&1; then
  echo "error: nfpm not found (install from https://nfpm.goreleaser.com)" >&2
  exit 1
fi

render_nfpm_config() {
  local arch="$1"
  sed \
    -e "s|\${STAGE}|$STAGE|g" \
    -e "s|\${NFPM_NAME}|$PKG_NAME|g" \
    -e "s|\${NFPM_BIN}|$BIN_NAME|g" \
    -e "s|\${NFPM_CLI}|$CLI_NAME|g" \
    -e "s|\${VERSION}|$IR_VERSION|g" \
    -e "s|\${NFPM_ARCH}|$arch|g" \
    "$ROOT/tools/nfpm-ir.yaml" >"$WORK/nfpm.yaml"
}

write_sha256() {
  local file="$1"
  local dir base
  dir="$(dirname "$file")"
  base="$(basename "$file")"
  (
    cd "$dir"
    if command -v sha256sum >/dev/null 2>&1; then
      sha256sum "$base" >"${base}.sha256"
    else
      shasum -a 256 "$base" >"${base}.sha256"
    fi
  )
}

for fmt in $FORMATS; do
  case "$fmt" in
    deb)
      render_nfpm_config "$DEB_ARCH"
      out="$DIST/${PKG_NAME}_${IR_VERSION}_${DEB_ARCH}.deb"
      (cd "$ROOT" && nfpm package -f "$WORK/nfpm.yaml" -p deb -t "$out")
      write_sha256 "$out"
      echo "==> created $out"
      ;;
    rpm)
      render_nfpm_config "$ARCH"
      RPM_VER="${IR_VERSION//-/\~}"
      out="$DIST/${PKG_NAME}-${RPM_VER}-1.${ARCH}.rpm"
      (cd "$ROOT" && nfpm package -f "$WORK/nfpm.yaml" -p rpm -t "$out")
      write_sha256 "$out"
      echo "==> created $out"
      ;;
    *)
      echo "error: unknown format '$fmt' (supported: deb, rpm)" >&2
      exit 2
      ;;
  esac
done

rm -rf "$WORK"
