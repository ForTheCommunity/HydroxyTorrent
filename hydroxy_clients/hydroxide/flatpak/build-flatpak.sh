#!/usr/bin/env bash
# Offline sandboxed Flatpak builder for Hydroxide (io.gitlab.ForTheCommunity.hydroxy_torrent).
# Usage: ./build-flatpak.sh [--out PATH] [--user] [--install]
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/../../.." && pwd)"
APP_ID="io.gitlab.ForTheCommunity.hydroxy_torrent"
MANIFEST="$SCRIPT_DIR/${APP_ID}.yml"
ARCH="$(uname -m)"

OUT_FLATPAK=""
USER_FLAG=()
INSTALL=0

while [ "$#" -gt 0 ]; do
  case "$1" in
    --out) shift; OUT_FLATPAK="$1" ;;
    --out=*) OUT_FLATPAK="${1#--out=}" ;;
    --user) USER_FLAG=(--user) ;;
    --install) INSTALL=1 ;;
    -h|--help) sed -n '2,3p' "$0"; exit 0 ;;
    *) echo "unknown option: $1" >&2; exit 2 ;;
  esac
  shift
done

VENDOR_DIR="$ROOT/target/flatpak-vendor"
VENDOR_CFG="$ROOT/target/flatpak-cargo-config.toml"
OUT_DIR="$ROOT/target/flatpak/hydroxide"
FLATPAK_BUNDLE="${OUT_FLATPAK:-$OUT_DIR/hydroxy_torrent_${ARCH}.flatpak}"

mkdir -p "$ROOT/target" "$OUT_DIR" "$(dirname "$FLATPAK_BUNDLE")"

echo "==> Vendoring Cargo dependencies for offline Flatpak sandbox..."
rm -rf "$VENDOR_DIR"
cargo vendor --manifest-path "$ROOT/Cargo.toml" --locked --versioned-dirs "$VENDOR_DIR" \
  | awk '/^\[/{p=1} p' \
  | sed "s|$VENDOR_DIR|vendor|g" > "$VENDOR_CFG"

EXTRA_ARGS=()
if [ ! -e /dev/fuse ] || [ -n "${CI:-}" ]; then
  EXTRA_ARGS+=(--disable-rofiles-fuse)
fi

# flatpak-builder --sandbox requires all local dir/file sources to live inside the
# manifest directory, so stage a temporary manifest at the workspace root.
STAGED_MANIFEST="$ROOT/.flatpak-${APP_ID}.yml"
trap 'rm -f "$STAGED_MANIFEST"' EXIT
sed \
  -e 's|path: ../../../target/|path: target/|g' \
  -e 's|path: ../../..|path: .|g' \
  "$MANIFEST" > "$STAGED_MANIFEST"

echo "==> Building Flatpak ($APP_ID)..."
flatpak-builder \
  "${USER_FLAG[@]}" \
  "${EXTRA_ARGS[@]}" \
  --state-dir="$OUT_DIR/.flatpak-builder" \
  --force-clean \
  --sandbox \
  --disable-cache \
  --repo="$OUT_DIR/repo" \
  "$OUT_DIR/build-dir" \
  "$STAGED_MANIFEST"

echo "==> Creating single-file bundle: $FLATPAK_BUNDLE"
flatpak build-bundle "$OUT_DIR/repo" "$FLATPAK_BUNDLE" "$APP_ID"
ls -lh "$FLATPAK_BUNDLE"

if [ "$INSTALL" -eq 1 ]; then
  flatpak install "${USER_FLAG[@]}" -y "$FLATPAK_BUNDLE"
fi
