#!/usr/bin/env bash
# Build and package a compile-time locked LightCraft spectral edition as a standalone
# macOS .app bundle and optionally install it to /Applications or create a DMG.
#
# Usage:
#   tools/install-macos-app.sh [--flavor <auto|alpha|ir|mono|bwir-color|irchrome|super-blue|uv|sam|dev>]
#                              [--install] [--dmg PATH] [--nikon-he | --no-nikon-he]
#                              [--skip-build] [--binary PATH]
#
# Auto-detection reads root `edition.toml` first so edition branches build their own standalone
# locked app automatically, falling back to branch/worktree conventions for test flavors.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
export MACOSX_DEPLOYMENT_TARGET=11.0
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target/editions-build}"

INSTALL=0
DMG_OUT=""
NIKON_HE_MODE="auto"
SKIP_BUILD=0
FLAVOR_ARG="${LIGHTCRAFT_EDITION:-auto}"
BINARY_OVERRIDE=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --flavor) FLAVOR_ARG="$2"; shift 2 ;;
    --install) INSTALL=1; shift ;;
    --dmg) DMG_OUT="$2"; shift 2 ;;
    --nikon-he) NIKON_HE_MODE="on"; shift ;;
    --no-nikon-he) NIKON_HE_MODE="off"; shift ;;
    --skip-build) SKIP_BUILD=1; shift ;;
    --binary) BINARY_OVERRIDE="$2"; SKIP_BUILD=1; shift 2 ;;
    -h | --help) sed -n '2,12p' "$0"; exit 0 ;;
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

normalize_flavor() {
  local raw
  raw="$(printf '%s' "$1" | tr '[:upper:]' '[:lower:]')"
  case "$raw" in
    alpha | 0.24-alpha | 0.24.0-ir.1-alpha.1 | 0.23-alpha | 0.23.0-ir.1-alpha.1 | lightcraft-ir-alpha) echo "alpha" ;;
    ir | master | main) echo "ir" ;;
    mono | monochrome | ir-mono) echo "mono" ;;
    bwir-color | bwir | false-color) echo "bwir-color" ;;
    irchrome | ir-chrome | aerochrome | chrome) echo "irchrome" ;;
    super-blue | superblue | super_blue | super-blue-ir | ir-blue | sb) echo "super-blue" ;;
    uv | ultraviolet) echo "uv" ;;
    sam | sam2 | sam3 | masks) echo "sam" ;;
    *) echo "dev" ;;
  esac
}

detect_flavor() {
  local raw
  raw="$(printf '%s' "$1" | tr '[:upper:]' '[:lower:]')"
  if [[ "$raw" != "auto" && -n "$raw" ]]; then
    normalize_flavor "$raw"
    return
  fi

  if [[ -f "$ROOT/edition.toml" ]]; then
    local toml_ed
    toml_ed="$(awk -F'=' '/^[[:space:]]*edition[[:space:]]*=/{v=$2; sub(/#.*/, "", v); gsub(/^[[:space:]]*"|"[[:space:]]*$/, "", v); print v; exit}' "$ROOT/edition.toml")"
    if [[ -n "$toml_ed" ]]; then
      normalize_flavor "$toml_ed"
      return
    fi
  fi

  local branch wt_name fork_ver
  branch="$(git -C "$ROOT" symbolic-ref --short HEAD 2>/dev/null || echo "")"
  wt_name="$(basename "$ROOT" | tr '[:upper:]' '[:lower:]')"
  fork_ver="$(awk -F'"' '/pub const FORK_VERSION/{print $2; exit}' "$ROOT/crates/ui-egui/src/ir_fork.rs" 2>/dev/null || true)"
  local combined
  combined="$(printf '%s/%s' "$branch" "$wt_name" | tr '[:upper:]' '[:lower:]')"

  if [[ "$branch" == sync/* || "$fork_ver" == *-alpha* ]]; then
    echo "alpha"
  elif [[ "$branch" == "ir" || "$branch" == irchrome/0.* || "$branch" == release* ]]; then
    echo "ir"
  elif [[ "$combined" == *sam* ]]; then
    echo "sam"
  elif [[ "$combined" == *super-blue* || "$combined" == *superblue* ]]; then
    echo "super-blue"
  elif [[ "$combined" == *mono* ]]; then
    echo "mono"
  elif [[ "$branch" == "uv" || "$combined" == */uv* || "$combined" == *uv-* ]]; then
    echo "uv"
  elif [[ "$branch" == *irchrome || "$branch" == *aerochrome* || "$wt_name" == "irchrome" ]]; then
    echo "irchrome"
  else
    echo "dev"
  fi
}

FLAVOR="$(detect_flavor "$FLAVOR_ARG")"
COMPILED_EDITION="$FLAVOR"
case "$FLAVOR" in
  alpha)
    APP_TITLE="LightCraft IR 0.24 Alpha"
    BUNDLE_ID="art.irchrome.lightcraft-ir-alpha"
    VER_SUFFIX="ir.1-alpha.1"
    ;;
  ir)
    APP_TITLE="LightCraft IR"
    BUNDLE_ID="art.irchrome.lightcraft-ir"
    VER_SUFFIX="ir"
    ;;
  mono)
    APP_TITLE="LightCraft Mono"
    BUNDLE_ID="art.irchrome.lightcraft-mono"
    VER_SUFFIX="mono"
    ;;
  bwir-color)
    APP_TITLE="LightCraft BWIR + False Color"
    BUNDLE_ID="art.irchrome.lightcraft-bwir-color"
    VER_SUFFIX="bwir-color"
    ;;
  irchrome)
    APP_TITLE="LightCraft IRChrome"
    BUNDLE_ID="art.irchrome.lightcraft-irchrome"
    VER_SUFFIX="irchrome"
    ;;
  super-blue)
    APP_TITLE="LightCraft SuperBlue"
    BUNDLE_ID="art.irchrome.lightcraft-superblue"
    VER_SUFFIX="superblue"
    ;;
  uv)
    APP_TITLE="LightCraft UV"
    BUNDLE_ID="art.irchrome.lightcraft-uv"
    VER_SUFFIX="uv"
    ;;
  sam)
    APP_TITLE="LightCraft SAM"
    BUNDLE_ID="art.irchrome.lightcraft-sam"
    VER_SUFFIX="sam"
    COMPILED_EDITION="ir"
    ;;
  *)
    FLAVOR="dev"
    APP_TITLE="LightCraft Dev"
    BUNDLE_ID="art.irchrome.lightcraft-dev"
    VER_SUFFIX="dev"
    COMPILED_EDITION="ir"
    ;;
esac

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
FORK_VER="$(awk -F'"' '/pub const FORK_VERSION/{print $2; exit}' "$ROOT/crates/ui-egui/src/ir_fork.rs" 2>/dev/null || true)"
if [[ "$FLAVOR" == "alpha" && -n "$FORK_VER" ]]; then
  FULL_VERSION="${LIGHTCRAFT_IR_VERSION:-$FORK_VER}"
else
  FULL_VERSION="${LIGHTCRAFT_IR_VERSION:-${SHORT_VERSION}-${VER_SUFFIX}+${BUILD_SHA}}"
fi

unset LIGHTCRAFT_IR_FLAVOR
export LIGHTCRAFT_IR_VERSION="$FULL_VERSION"
export LIGHTCRAFT_EDITION="$COMPILED_EDITION"
if [[ "$FLAVOR" != "sam" && "$FLAVOR" != "dev" ]]; then
  export LIGHTCRAFT_LOCK_EDITION="1"
else
  unset LIGHTCRAFT_LOCK_EDITION
fi

verify_nikon_he_binary() {
  local bin="$1"
  local expected="$2"
  local sym_file
  sym_file="$(mktemp)"
  nm "$bin" >"$sym_file" 2>/dev/null || true
  local has_symbol=0
  if grep -Eq "lightcraft_nikon_he|lc_nikon_he_decode|libraw_" "$sym_file"; then
    has_symbol=1
  fi
  rm -f "$sym_file"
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

  echo "==> ${APP_TITLE} (flavor=${FLAVOR}, edition=${COMPILED_EDITION}) ${FULL_VERSION} [commit ${BUILD_SHA}, bundle=${BUNDLE_ID}, nikon-he=${nikon_he}]"

  if [[ "$SKIP_BUILD" = 0 ]]; then
    local build_args=(build --release --locked -p lightcraft -p lightcraft-cli)
    if [[ "$nikon_he" = 1 ]]; then
      build_args+=(--features lightcraft/nikon-he,lightcraft-cli/nikon-he)
    fi
    (cd "$ROOT" && cargo "${build_args[@]}")
  fi

  local bin="${BINARY_OVERRIDE:-$CARGO_TARGET_DIR/release/lightcraft}"
  if [[ ! -x "$bin" ]]; then
    echo "error: binary not found at $bin" >&2
    exit 1
  fi
  if [[ -z "$BINARY_OVERRIDE" ]]; then
    verify_nikon_he_binary "$bin" "$nikon_he"
  fi

  local work="$CARGO_TARGET_DIR/macos-bundle-${FLAVOR}"
  local app="$work/${APP_TITLE}.app"
  rm -rf "$work"
  mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources/Licenses"

  cp "$bin" "$app/Contents/MacOS/${APP_TITLE}"
  if [[ "$FLAVOR" == "ir" ]]; then
    cp "$ROOT/assets/app-icon/lightcraft-ir.icns" "$app/Contents/Resources/LightCraft.icns"
  else
    local icon_work="$work/icons"
    local swift_args=()
    if [[ -n "${SDKROOT:-}" && -d "${SDKROOT}" ]]; then
      swift_args+=(-sdk "$SDKROOT")
    elif [[ -d "/Library/Developer/CommandLineTools/SDKs/MacOSX26.5.sdk" ]]; then
      swift_args+=(-sdk "/Library/Developer/CommandLineTools/SDKs/MacOSX26.5.sdk")
    fi
    swift "${swift_args[@]}" "$ROOT/tools/gen-flavor-icon.swift" "$FLAVOR" "$ROOT/assets/app-icon/lightcraft-ir-1024.png" "$icon_work"
    cp "$icon_work/LightCraft.icns" "$app/Contents/Resources/LightCraft.icns"
    cp "$icon_work/LightCraft-window-icon.png" "$app/Contents/Resources/LightCraft-window-icon.png"
  fi

  sed \
    -e "s|<string>LightCraft</string>|<string>${APP_TITLE}</string>|g" \
    -e "s|<string>ai.storyteller.lightcraft</string>|<string>${BUNDLE_ID}</string>|g" \
    -e "s/@VERSION@/$FULL_VERSION/g" \
    -e "s/@SHORT_VERSION@/$SHORT_VERSION/g" \
    -e "s/@BUILD_SHA@/$BUILD_SHA/g" \
    "$ROOT/packaging/macos/Info.plist.in" >"$app/Contents/Info.plist"

  /usr/libexec/PlistBuddy -c "Set :CFBundleIconFile LightCraft" "$app/Contents/Info.plist"
  /usr/libexec/PlistBuddy -c "Add :LightCraftIRFlavor string $FLAVOR" "$app/Contents/Info.plist"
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
  codesign --force --sign - --timestamp=none --options runtime --entitlements "$entitlements" "$app/Contents/MacOS/${APP_TITLE}"
  codesign --force --sign - --timestamp=none --options runtime --entitlements "$entitlements" "$app"
  codesign --verify --strict --deep --verbose=2 "$app"

  if [[ "$do_install" = 1 ]]; then
    local dest="/Applications/${APP_TITLE}.app"
    echo "==> installing to $dest (flavor=${FLAVOR}, nikon-he=${nikon_he})"
    rm -rf "$dest"
    ditto "$app" "$dest"
    touch "$dest"
    codesign --verify --strict --deep "$dest"
    echo "==> installed: $dest"
  fi

  if [[ -n "$dmg_path" ]]; then
    mkdir -p "$(dirname "$dmg_path")"
    local stage="$work/dmg"
    mkdir -p "$stage"
    ditto "$app" "$stage/${APP_TITLE}.app"
    ln -s /Applications "$stage/Applications"
    rm -f "$dmg_path"
    hdiutil create -srcfolder "$stage" -volname "${APP_TITLE}" -fs HFS+ -format UDZO \
      -imagekey zlib-level=9 -ov "$dmg_path"
    shasum -a 256 "$dmg_path" > "${dmg_path}.sha256"
    echo "==> created DMG: $dmg_path"
    cat "${dmg_path}.sha256"
  fi

  rm -rf "$work"
}

if [[ -n "$DMG_OUT" && "$INSTALL" = 1 && "$INSTALL_NIKON_HE" = 1 && -z "$BINARY_OVERRIDE" ]]; then
  build_and_bundle 0 0 "$DMG_OUT"
  build_and_bundle 1 1 ""
elif [[ -n "$DMG_OUT" ]]; then
  build_and_bundle 0 "$INSTALL" "$DMG_OUT"
else
  build_and_bundle "$INSTALL_NIKON_HE" 1 ""
fi
