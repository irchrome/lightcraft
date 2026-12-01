#!/usr/bin/env bash
# Build and package the LightCraft IR fork as a standalone macOS .app bundle
# (`LightCraft IR.app`, bundle ID `art.irchrome.lightcraft-ir`) and optionally
# install it to /Applications or create a distributable DMG.
#
# Usage:
#   tools/install-macos-app.sh [--install] [--dmg PATH] [--nikon-he | --no-nikon-he] [--skip-build]
#
# Options:
#   --install       Install the built bundle to /Applications/LightCraft IR.app
#                   (auto-enables Nikon HE NEF decoding when local LibRaw is present)
#   --dmg PATH      Create a pure-Rust drag-to-Applications DMG at PATH (plus .sha256);
#                   never bundles LGPL LibRaw
#   --nikon-he      Force local LibRaw Nikon HE NEF decoding for --install (refused with --dmg)
#   --no-nikon-he   Force pure-Rust build (disable local LibRaw even when installed)
#   --skip-build    Reuse existing release binary in $CARGO_TARGET_DIR/release/lightcraft
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
export MACOSX_DEPLOYMENT_TARGET=11.0
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target/ir-agent}"

INSTALL=0
DMG_OUT=""
NIKON_HE_MODE="auto"
SKIP_BUILD=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --install) INSTALL=1; shift ;;
    --dmg) DMG_OUT="$2"; shift 2 ;;
    --nikon-he) NIKON_HE_MODE="on"; shift ;;
    --no-nikon-he) NIKON_HE_MODE="off"; shift ;;
    --skip-build) SKIP_BUILD=1; shift ;;
    -h | --help) sed -n '2,17p' "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done

if [[ "$INSTALL" = 0 && -z "$DMG_OUT" ]]; then
  INSTALL=1
fi

if [[ "$NIKON_HE_MODE" = "on" && -n "$DMG_OUT" ]]; then
  echo "error: refusing to package --nikon-he (LGPL LibRaw) into a distributable DMG" >&2
  exit 2
fi

LIBRAW_ROOT="${LIBRAW_DIR:-$HOME/Documents/_vendor/LibRaw}"
case "$NIKON_HE_MODE" in
  on) INSTALL_NIKON_HE=1 ;;
  off) INSTALL_NIKON_HE=0 ;;
  auto)
    if [[ -f "$LIBRAW_ROOT/lib/libraw.a" ]]; then
      INSTALL_NIKON_HE=1
    else
      INSTALL_NIKON_HE=0
    fi
    ;;
esac

if [[ "$INSTALL" = 1 && -n "$DMG_OUT" && "$SKIP_BUILD" = 1 && "$INSTALL_NIKON_HE" = 1 ]]; then
  echo "error: --skip-build cannot produce both a pure-Rust DMG and a Nikon HE local install" >&2
  exit 2
fi

SHORT_VERSION="$(awk '
  /^\[/ { in_pkg = ($0 == "[workspace.package]"); next }
  in_pkg && $1 == "version" { gsub(/[" ]/, "", $3); print $3; exit }
' "$ROOT/Cargo.toml")"
BUILD_SHA="$(git -C "$ROOT" rev-parse --short HEAD 2>/dev/null || echo unknown)"
FULL_VERSION="${LIGHTCRAFT_IR_VERSION:-${SHORT_VERSION}-ir}"
export LIGHTCRAFT_IR_VERSION="$FULL_VERSION"

verify_nikon_he_binary() {
  local bin="$1"
  local expected="$2"
  local has_symbol=0
  if nm "$bin" 2>/dev/null | grep -E "lightcraft_nikon_he|lc_nikon_he_decode|libraw_" >/dev/null; then
    has_symbol=1
  fi
  if [[ "$expected" = 0 && "$has_symbol" = 1 ]]; then
    echo "error: pure-Rust build unexpectedly links Nikon HE / LibRaw symbols ($bin)" >&2
    exit 1
  fi
  if [[ "$expected" = 1 && "$has_symbol" = 0 ]]; then
    echo "error: --nikon-he build is missing Nikon HE / LibRaw symbols ($bin)" >&2
    exit 1
  fi
}

build_and_bundle() {
  local nikon_he="$1"
  local do_install="$2"
  local dmg_path="$3"

  echo "==> LightCraft IR ${FULL_VERSION} (commit ${BUILD_SHA}, nikon-he=${nikon_he}, install=${do_install}, dmg=${dmg_path:-none})"

  if [[ "$SKIP_BUILD" = 0 ]]; then
    local build_args=(build --release -p lightcraft -p lightcraft-cli)
    if [[ "$nikon_he" = 1 ]]; then
      build_args+=(--features lightcraft/nikon-he,lightcraft-cli/nikon-he)
    fi
    (cd "$ROOT" && cargo "${build_args[@]}")
  fi

  local bin="$CARGO_TARGET_DIR/release/lightcraft"
  if [[ ! -x "$bin" ]]; then
    echo "error: binary not found at $bin" >&2
    exit 1
  fi
  verify_nikon_he_binary "$bin" "$nikon_he"

  local work="$CARGO_TARGET_DIR/macos-ir-bundle"
  local app="$work/LightCraft IR.app"
  rm -rf "$work"
  mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources/Licenses"

  cp "$bin" "$app/Contents/MacOS/LightCraft IR"
  cp "$ROOT/assets/app-icon/lightcraft-ir.icns" "$app/Contents/Resources/LightCraft.icns"

  sed \
    -e "s|<string>LightCraft</string>|<string>LightCraft IR</string>|g" \
    -e "s|<string>ai.storyteller.lightcraft</string>|<string>art.irchrome.lightcraft-ir</string>|g" \
    -e "s|<string>LightCraft IR</string><!--icon-->|<string>LightCraft</string>|g" \
    -e "s/@VERSION@/$FULL_VERSION/g" \
    -e "s/@SHORT_VERSION@/$SHORT_VERSION/g" \
    -e "s/@BUILD_SHA@/$BUILD_SHA/g" \
    "$ROOT/packaging/macos/Info.plist.in" >"$app/Contents/Info.plist"

  # Keep CFBundleIconFile pointing to LightCraft.icns and record Nikon HE status
  /usr/libexec/PlistBuddy -c "Set :CFBundleIconFile LightCraft" "$app/Contents/Info.plist"
  local nikon_he_bool="false"
  if [[ "$nikon_he" = 1 ]]; then
    nikon_he_bool="true"
  fi
  /usr/libexec/PlistBuddy -c "Add :LightCraftNikonHE bool $nikon_he_bool" "$app/Contents/Info.plist"
  plutil -lint "$app/Contents/Info.plist" >/dev/null
  printf 'APPL????' >"$app/Contents/PkgInfo"

  for f in README.md LICENSE-MIT LICENSE-APACHE NOTICE; do
    [[ -f "$ROOT/$f" ]] && cp "$ROOT/$f" "$app/Contents/Resources/Licenses/"
  done
  [[ -f "$ROOT/assets/fonts/OFL-Inter.txt" ]] && cp "$ROOT/assets/fonts/OFL-Inter.txt" "$app/Contents/Resources/Licenses/"

  xattr -cr "$app"
  local entitlements="$ROOT/packaging/macos/entitlements.plist"
  codesign --force --sign - --timestamp=none --options runtime --entitlements "$entitlements" "$app/Contents/MacOS/LightCraft IR"
  codesign --force --sign - --timestamp=none --options runtime --entitlements "$entitlements" "$app"
  codesign --verify --strict --deep --verbose=2 "$app"

  if [[ "$do_install" = 1 ]]; then
    local dest="/Applications/LightCraft IR.app"
    echo "==> installing to $dest (nikon-he=${nikon_he})"
    rm -rf "$dest"
    ditto "$app" "$dest"
    codesign --verify --strict --deep "$dest"
    echo "==> installed: $dest"
  fi

  if [[ -n "$dmg_path" ]]; then
    mkdir -p "$(dirname "$dmg_path")"
    local stage="$work/dmg"
    mkdir -p "$stage"
    ditto "$app" "$stage/LightCraft IR.app"
    ln -s /Applications "$stage/Applications"
    rm -f "$dmg_path"
    hdiutil create -srcfolder "$stage" -volname "LightCraft IR" -fs HFS+ -format UDZO \
      -imagekey zlib-level=9 -ov "$dmg_path"
    shasum -a 256 "$dmg_path" > "${dmg_path}.sha256"
    echo "==> created DMG: $dmg_path"
    cat "${dmg_path}.sha256"
  fi

  rm -rf "$work"
}

if [[ -n "$DMG_OUT" && "$INSTALL" = 1 && "$INSTALL_NIKON_HE" = 1 ]]; then
  build_and_bundle 0 0 "$DMG_OUT"
  build_and_bundle 1 1 ""
elif [[ -n "$DMG_OUT" ]]; then
  build_and_bundle 0 "$INSTALL" "$DMG_OUT"
else
  build_and_bundle "$INSTALL_NIKON_HE" 1 ""
fi
