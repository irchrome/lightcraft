#!/bin/sh
# Install the open Apache-2.0 / MIT AI mask models (`SAM 2.1 Large` + `BEN2` + `EoMT` + `OWLv2`)
# for LightCraft IR.
#
# All repositories are ungated on Hugging Face and licensed under Apache-2.0 or MIT (~2.27 GB total).
#
# Options:
#     --sam2-dir DIR       where to install SAM 2.1 Large (default: <config>/models/sam2 or LIGHTCRAFT_SAM2_DIR)
#     --ben2-dir DIR       where to install BEN2 (default: <config>/models/ben2 or LIGHTCRAFT_BEN2_DIR)
#     --eomt-dir DIR       where to install EoMT (default: <config>/models/eomt or LIGHTCRAFT_EOMT_DIR)
#     --owlv2-dir DIR      where to install OWLv2 (default: <config>/models/owlv2 or LIGHTCRAFT_OWLV2_DIR)
#     --check              only verify an existing installation
set -eu

SAM2_REV="665f8e2ad61cf5f53d65644ff27c8ee525124610"
SAM2_URL="https://huggingface.co/facebook/sam2.1-hiera-large/resolve/$SAM2_REV"
SAM2_SHA256="dc407dce21301fd94abb395c5099b4f2c455fdc8a8f261ac3d0ea6d4cd197230"
SAM2_SIZE=897897416

BEN2_REV="e48a20765fb421d19dcdb0bf3cc61e802ca5ec8f"
BEN2_URL="https://huggingface.co/PramaLLC/BEN2/resolve/$BEN2_REV"
BEN2_SHA256="ea8b7907176a09667c86343dc7d00de6a6d871076cb90bb5f753618fd6fb3ebb"
BEN2_SIZE=380577976

EOMT_REV="1ac497947a2410fdb05279c5907c5209af37b9f1"
EOMT_URL="https://huggingface.co/tue-mps/coco_panoptic_eomt_base_640_2x/resolve/$EOMT_REV"
EOMT_SHA256="a218e385e5519f05c6d6fc8175f9dac132f4545682ed432be6285e9dc91e9461"
EOMT_SIZE=374676836

OWLV2_REV="cfd3195ba4ea9592eec887ded089f4c08eff231d"
OWLV2_URL="https://huggingface.co/google/owlv2-base-patch16-ensemble/resolve/$OWLV2_REV"
VOCAB_SHA256="e089ad92ba36837a0d31433e555c8f45fe601ab5c221d4f607ded32d9f7a4349"
VOCAB_SIZE=1059962
MERGES_SHA256="9fd691f7c8039210e0fced15865466c65820d09b63988b0174bfe25de299051a"
MERGES_SIZE=524619
OWLV2_SHA256="e1e130b9e404cf91a75ad45644c1da9d7fa5284085eecc864266a6923efb99e7"
OWLV2_SIZE=619918824

CHECK_ONLY=0

case "$(uname -s)" in
    Darwin) MODELS_BASE="$HOME/Library/Application Support/LightCraft/models" ;;
    *) MODELS_BASE="${XDG_CONFIG_HOME:-$HOME/.config}/lightcraft/models" ;;
esac
SAM2_DIR="${LIGHTCRAFT_SAM2_DIR:-$MODELS_BASE/sam2}"
BEN2_DIR="${LIGHTCRAFT_BEN2_DIR:-$MODELS_BASE/ben2}"
EOMT_DIR="${LIGHTCRAFT_EOMT_DIR:-$MODELS_BASE/eomt}"
OWLV2_DIR="${LIGHTCRAFT_OWLV2_DIR:-$MODELS_BASE/owlv2}"

while [ $# -gt 0 ]; do
    case "$1" in
        --sam2-dir) SAM2_DIR="$2"; shift 2 ;;
        --ben2-dir) BEN2_DIR="$2"; shift 2 ;;
        --eomt-dir) EOMT_DIR="$2"; shift 2 ;;
        --owlv2-dir) OWLV2_DIR="$2"; shift 2 ;;
        --check) CHECK_ONLY=1; shift ;;
        -h|--help) sed -n '2,13p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "unknown option: $1 (see --help)" >&2; exit 2 ;;
    esac
done

sha256() {
    if command -v shasum >/dev/null 2>&1; then shasum -a 256 "$1" | cut -d' ' -f1
    else sha256sum "$1" | cut -d' ' -f1; fi
}

verify_file() {
    path=$1 size=$2 want=$3
    [ -s "$path" ] || { echo "missing: $path" >&2; return 1; }
    have=$(wc -c < "$path" | tr -d ' ')
    if [ "$have" != "$size" ]; then
        echo "$path: size mismatch ($have != $size)" >&2
        return 1
    fi
    got=$(sha256 "$path")
    if [ "$got" != "$want" ]; then
        echo "$path: SHA-256 mismatch (got $got)" >&2
        return 1
    fi
}

verify() {
    verify_file "$SAM2_DIR/model.safetensors" "$SAM2_SIZE" "$SAM2_SHA256"
    verify_file "$BEN2_DIR/model.safetensors" "$BEN2_SIZE" "$BEN2_SHA256"
    verify_file "$EOMT_DIR/model.safetensors" "$EOMT_SIZE" "$EOMT_SHA256"
    verify_file "$OWLV2_DIR/vocab.json" "$VOCAB_SIZE" "$VOCAB_SHA256"
    verify_file "$OWLV2_DIR/merges.txt" "$MERGES_SIZE" "$MERGES_SHA256"
    verify_file "$OWLV2_DIR/model.safetensors" "$OWLV2_SIZE" "$OWLV2_SHA256"
    echo "Open AI mask models verified:"
    echo "  SAM 2.1 Large: $SAM2_DIR"
    echo "  BEN2:          $BEN2_DIR"
    echo "  EoMT:          $EOMT_DIR"
    echo "  OWLv2:         $OWLV2_DIR"
}

if [ "$CHECK_ONLY" = 1 ]; then verify; exit $?; fi

command -v curl >/dev/null 2>&1 || { echo "curl is required" >&2; exit 1; }
mkdir -p "$SAM2_DIR" "$BEN2_DIR" "$EOMT_DIR" "$OWLV2_DIR"

fetch_verified() {
    url=$1 dest=$2 size=$3 want=$4
    if [ -s "$dest" ] && [ "$(wc -c < "$dest" | tr -d ' ')" = "$size" ] && [ "$(sha256 "$dest")" = "$want" ]; then
        echo "already installed: $dest"
        return 0
    fi
    echo "fetching $dest ($size bytes)…"
    part="$dest.part"
    rm -f "$dest"
    if [ -f "$part" ] && [ "$(wc -c < "$part" | tr -d ' ')" -ge "$size" ]; then rm -f "$part"; fi
    code=$(curl --proto '=https' -fsSL -C - -w '%{http_code}' -o "$part" "$url") || true
    case "$code" in
        200|206) ;;
        416)
            rm -f "$part"
            code=$(curl --proto '=https' -fsSL -w '%{http_code}' -o "$part" "$url") || true
            [ "$code" = 200 ] || { echo "download failed ($code): $url" >&2; return 1; }
            ;;
        *) echo "download failed (${code:-no response}): $url" >&2; return 1 ;;
    esac
    verify_file "$part" "$size" "$want" || { rm -f "$part"; return 1; }
    mv -f "$part" "$dest"
}

fetch_verified "$SAM2_URL/model.safetensors" "$SAM2_DIR/model.safetensors" "$SAM2_SIZE" "$SAM2_SHA256"
fetch_verified "$BEN2_URL/model.safetensors" "$BEN2_DIR/model.safetensors" "$BEN2_SIZE" "$BEN2_SHA256"
fetch_verified "$EOMT_URL/model.safetensors" "$EOMT_DIR/model.safetensors" "$EOMT_SIZE" "$EOMT_SHA256"
fetch_verified "$OWLV2_URL/vocab.json" "$OWLV2_DIR/vocab.json" "$VOCAB_SIZE" "$VOCAB_SHA256"
fetch_verified "$OWLV2_URL/merges.txt" "$OWLV2_DIR/merges.txt" "$MERGES_SIZE" "$MERGES_SHA256"
fetch_verified "$OWLV2_URL/model.safetensors" "$OWLV2_DIR/model.safetensors" "$OWLV2_SIZE" "$OWLV2_SHA256"

verify
