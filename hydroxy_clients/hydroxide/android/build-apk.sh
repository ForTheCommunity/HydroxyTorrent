#!/usr/bin/env bash
# Gradle-free Android APK builder for hydroxide (Rune UI + embedded BitTorrent engine).
# Usage: ./build-apk.sh [--abi arm64-v8a|armeabi-v7a|x86_64] [--release] [--install]
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/../../.." && pwd)"
PKG="hydroxide"
LIB_STEM="hydroxide"
APP_ID="io.gitlab.ForTheCommunity.hydroxy_torrent"
ACTIVITY=".HydroxideActivity"

ABI="arm64-v8a"
PROFILE="debug"
CARGO_PROFILE_ARGS=()
INSTALL=0

while [ "$#" -gt 0 ]; do
  case "$1" in
    --abi) shift; ABI="$1" ;;
    --abi=*) ABI="${1#--abi=}" ;;
    --release) PROFILE="release"; CARGO_PROFILE_ARGS=(--release) ;;
    --install) INSTALL=1 ;;
    -h|--help) sed -n '2,3p' "$0"; exit 0 ;;
    *) echo "unknown option: $1" >&2; exit 2 ;;
  esac
  shift
done

case "$ABI" in
  arm64-v8a)   TARGET="aarch64-linux-android"; NDK_CLANG_PREFIX="aarch64-linux-android" ;;
  armeabi-v7a) TARGET="armv7-linux-androideabi"; NDK_CLANG_PREFIX="armv7a-linux-androideabi" ;;
  x86_64)      TARGET="x86_64-linux-android"; NDK_CLANG_PREFIX="x86_64-linux-android" ;;
  *) echo "unsupported ABI: $ABI (expected arm64-v8a, armeabi-v7a, or x86_64)" >&2; exit 2 ;;
esac

SDK="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}"
if [ -z "$SDK" ] || [ ! -d "$SDK" ]; then
  echo "ANDROID_HOME (or ANDROID_SDK_ROOT) is not set" >&2
  exit 1
fi

NDK="${ANDROID_NDK_LATEST_HOME:-${ANDROID_NDK_HOME:-}}"
if [ -z "$NDK" ] && [ -d "$SDK/ndk" ]; then
  NDK="$(ls -1d "$SDK"/ndk/* 2>/dev/null | sort -V | tail -n 1)"
fi
if [ -z "$NDK" ] || [ ! -d "$NDK" ]; then
  echo "Android NDK not found under $SDK/ndk" >&2
  exit 1
fi

PLATFORM_DIR="$(ls -1d "$SDK"/platforms/android-* 2>/dev/null | sort -V | tail -n 1)"
BUILD_TOOLS="$(ls -1d "$SDK"/build-tools/* 2>/dev/null | sort -V | tail -n 1)"
ANDROID_JAR="$PLATFORM_DIR/android.jar"
NDK_BIN="$NDK/toolchains/llvm/prebuilt/linux-x86_64/bin"
[ -d "$NDK_BIN" ] || NDK_BIN="$NDK/toolchains/llvm/prebuilt/darwin-arm64/bin"
[ -d "$NDK_BIN" ] || NDK_BIN="$NDK/toolchains/llvm/prebuilt/darwin-x86_64/bin"

MIN_API="${MIN_API:-24}"
CC_PATH="$NDK_BIN/${NDK_CLANG_PREFIX}${MIN_API}-clang"
AR_PATH="$NDK_BIN/llvm-ar"

TARGET_ENV="${TARGET//-/_}"
TARGET_UPPER="$(printf '%s' "$TARGET_ENV" | tr '[:lower:]' '[:upper:]')"
export "CC_${TARGET_ENV}=$CC_PATH"
export "AR_${TARGET_ENV}=$AR_PATH"
export "CARGO_TARGET_${TARGET_UPPER}_LINKER=$CC_PATH"

echo "Building $PKG ($TARGET, $PROFILE)..."
cargo build --manifest-path "$ROOT/Cargo.toml" --lib --target "$TARGET" -p "$PKG" "${CARGO_PROFILE_ARGS[@]}"

SO_PATH="${CARGO_TARGET_DIR:-$ROOT/target}/$TARGET/$PROFILE/lib${LIB_STEM}.so"
if [ ! -f "$SO_PATH" ]; then
  echo "Expected shared library not found: $SO_PATH" >&2
  exit 1
fi

# Locate Rune's Android Kotlin host sources from RUNE_SRC or Cargo git checkout
RUNE_KOTLIN_DIR=""
if [ -n "${RUNE_SRC:-}" ] && [ -d "$RUNE_SRC/crates/rune/android/src/main/java/dev/rune" ]; then
  RUNE_KOTLIN_DIR="$RUNE_SRC/crates/rune/android/src/main/java/dev/rune"
else
  CARGO_HOME_DIR="${CARGO_HOME:-$HOME/.cargo}"
  RUNE_KOTLIN_DIR="$(ls -1d "$CARGO_HOME_DIR"/git/checkouts/rune-*/*/crates/rune/android/src/main/java/dev/rune 2>/dev/null | head -n 1 || true)"
fi
if [ -z "$RUNE_KOTLIN_DIR" ] || [ ! -d "$RUNE_KOTLIN_DIR" ]; then
  echo "Could not locate Rune Kotlin sources; set RUNE_SRC=/path/to/rune" >&2
  exit 1
fi

OUT="$ROOT/target/android/$PKG/$ABI"
rm -rf "$OUT"
mkdir -p "$OUT/dex" "$OUT/apk/lib/$ABI"

echo "Linking AndroidManifest.xml..."
"$BUILD_TOOLS/aapt2" link \
  -I "$ANDROID_JAR" \
  --manifest "$SCRIPT_DIR/AndroidManifest.xml" \
  -o "$OUT/unaligned.apk"

echo "Compiling Kotlin host (dev.rune + HydroxideActivity)..."
kotlinc -cp "$ANDROID_JAR" -jvm-target 11 -d "$OUT/classes.jar" \
  "$RUNE_KOTLIN_DIR"/*.kt \
  "$SCRIPT_DIR/src/main/java/io/gitlab/ForTheCommunity/hydroxy_torrent/HydroxideActivity.kt"

KOTLINC_BIN="$(command -v kotlinc)"
KOTLIN_HOME="$(cd "$(dirname "$KOTLINC_BIN")/.." && pwd)"
D8_INPUTS=("$OUT/classes.jar")
[ -f "$KOTLIN_HOME/lib/kotlin-stdlib.jar" ] && D8_INPUTS+=("$KOTLIN_HOME/lib/kotlin-stdlib.jar")
[ -f "$KOTLIN_HOME/libexec/lib/kotlin-stdlib.jar" ] && D8_INPUTS+=("$KOTLIN_HOME/libexec/lib/kotlin-stdlib.jar")

"$BUILD_TOOLS/d8" --lib "$ANDROID_JAR" --min-api "$MIN_API" --output "$OUT/dex" "${D8_INPUTS[@]}"

echo "Staging & stripping lib${LIB_STEM}.so..."
cp "$OUT"/dex/classes*.dex "$OUT/apk/"
STAGED_SO="$OUT/apk/lib/$ABI/lib${LIB_STEM}.so"
if [ -x "$NDK_BIN/llvm-strip" ]; then
  "$NDK_BIN/llvm-strip" --strip-debug -o "$STAGED_SO" "$SO_PATH"
else
  cp "$SO_PATH" "$STAGED_SO"
fi

(
  cd "$OUT/apk"
  zip -q "$OUT/unaligned.apk" classes*.dex
  zip -q -0 "$OUT/unaligned.apk" "lib/$ABI/lib${LIB_STEM}.so"
)

"$BUILD_TOOLS/zipalign" -f -P 16 4 "$OUT/unaligned.apk" "$OUT/aligned.apk"

KEYSTORE="$OUT/debug.keystore"
keytool -genkeypair -noprompt -keystore "$KEYSTORE" -storepass android -keypass android \
  -alias androiddebugkey -keyalg RSA -keysize 2048 -validity 10000 \
  -dname "CN=Hydroxide Debug,O=HydroxyTorrent,C=US" >/dev/null 2>&1

APK="$OUT/${PKG}-${ABI}.apk"
"$BUILD_TOOLS/apksigner" sign --ks "$KEYSTORE" --ks-pass pass:android --key-pass pass:android \
  --out "$APK" "$OUT/aligned.apk"

echo "Built APK: $APK"
if [ "$INSTALL" -eq 1 ]; then
  adb install -r "$APK"
  adb shell am start -n "$APP_ID/$ACTIVITY"
fi
