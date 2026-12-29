#!/usr/bin/env bash
set -euo pipefail

# Builds the Hydroxy RC Rune WebAssembly Web UI bundle (`hydroxy_rc_web_ui.tar.gz`)
# compatible with `hydroxy_daemon`'s static Web UI server (`hydroxy_clients/hydroxy_daemon/src/web_ui.rs`).
#
# Uses non-JSPI Rune features (`default-features = false` + `web-browser`) so the
# bundle works across Chrome, Firefox, and Safari (WebGPU with automatic CpuPainter fallback).

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "$SCRIPT_DIR/../../.." && pwd)"
OUT_DIR="${1:-$ROOT_DIR/target/hydroxy_rc_web_ui}"
ARCHIVE_PATH="${2:-$ROOT_DIR/target/hydroxy_rc_web_ui.tar.gz}"

if ! command -v wasm-bindgen >/dev/null 2>&1; then
  echo "ERROR: wasm-bindgen CLI not found. Install matching version:" >&2
  echo "  cargo install wasm-bindgen-cli --version 0.2.129 --locked" >&2
  exit 1
fi

echo "==> Building hydroxy_rc for wasm32-unknown-unknown (release)..."
cargo build \
  --manifest-path "$ROOT_DIR/Cargo.toml" \
  -p hydroxy_rc \
  --lib \
  --target wasm32-unknown-unknown \
  --release

WASM_IN="$ROOT_DIR/target/wasm32-unknown-unknown/release/hydroxy_rc.wasm"
rm -rf "$OUT_DIR"
mkdir -p "$OUT_DIR/pkg"
cp "$SCRIPT_DIR/index.html" "$OUT_DIR/index.html"

echo "==> Running wasm-bindgen..."
wasm-bindgen \
  --target web \
  --no-typescript \
  --out-dir "$OUT_DIR/pkg" \
  "$WASM_IN"

if command -v wasm-opt >/dev/null 2>&1; then
  echo "==> Optimizing WASM with wasm-opt -Oz..."
  wasm-opt -Oz \
    -o "$OUT_DIR/pkg/hydroxy_rc_bg.opt.wasm" \
    "$OUT_DIR/pkg/hydroxy_rc_bg.wasm"
  mv "$OUT_DIR/pkg/hydroxy_rc_bg.opt.wasm" "$OUT_DIR/pkg/hydroxy_rc_bg.wasm"
fi

echo "==> Packaging $ARCHIVE_PATH..."
tar -czf "$ARCHIVE_PATH" -C "$OUT_DIR" .
ls -lh "$ARCHIVE_PATH"
echo "Done! Drop $ARCHIVE_PATH into hydroxy_daemon releases or extract to data_dir/web_ui."
