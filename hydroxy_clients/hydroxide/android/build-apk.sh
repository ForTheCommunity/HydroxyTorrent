#!/usr/bin/env bash
# Gradle-free Android APK builder for hydroxide (Rune UI + embedded BitTorrent engine).
# Usage: ./build-apk.sh [--abi arm64-v8a|armeabi-v7a|x86_64|universal] [--release] [--out PATH] [--install]
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/../../.." && pwd)"
PKG="hydroxide"
LIB_STEM="hydroxide"
APP_ID="io.gitlab.ForTheCommunity.hydroxy_torrent"
ACTIVITY=".HydroxideActivity"
ICON_PNG="$ROOT/assets/logo/hydroxy_torrent_logo.png"

ABI="arm64-v8a"
PROFILE="debug"
CARGO_PROFILE_ARGS=()
OUT_APK=""
INSTALL=0

while [ "$#" -gt 0 ]; do
  case "$1" in
    --abi) shift; ABI="$1" ;;
    --abi=*) ABI="${1#--abi=}" ;;
    --release) PROFILE="release"; CARGO_PROFILE_ARGS=(--release) ;;
    --out) shift; OUT_APK="$1" ;;
    --out=*) OUT_APK="${1#--out=}" ;;
    --install) INSTALL=1 ;;
    -h|--help) sed -n '2,3p' "$0"; exit 0 ;;
    *) echo "unknown option: $1" >&2; exit 2 ;;
  esac
  shift
done

case "$ABI" in
  arm64-v8a)   ABIS=("arm64-v8a"); ABI_CODE=3 ;;
  armeabi-v7a) ABIS=("armeabi-v7a"); ABI_CODE=2 ;;
  x86_64)      ABIS=("x86_64"); ABI_CODE=1 ;;
  universal)   ABIS=("arm64-v8a" "armeabi-v7a" "x86_64"); ABI_CODE=0 ;;
  *) echo "unsupported ABI: $ABI (expected arm64-v8a, armeabi-v7a, x86_64, or universal)" >&2; exit 2 ;;
esac

# Read centralized workspace version from root Cargo.toml
APP_VERSION="${APP_VERSION:-$(awk -F'"' '/^\[workspace\.package\]/{in_pkg=1;next} /^\[/{in_pkg=0} in_pkg && /^version[[:space:]]*=/{print $2; exit}' "$ROOT/Cargo.toml")}"
if [ -z "$APP_VERSION" ]; then
  APP_VERSION="0.1.0"
fi

# Compute strictly increasing Android versionCode from SemVer + ABI suffix
compute_version_code() {
  local ver="${1#v}"
  ver="${ver#pre-release-v}"
  local core="${ver%%-*}"
  local pre=""
  [[ "$ver" == *-* ]] && pre="${ver#*-}"
  IFS='.' read -r maj min pat <<< "$core"
  maj="${maj:-0}"; min="${min:-0}"; pat="${pat:-0}"
  local pre_val=99
  if [ -n "$pre" ]; then
    local pre_num
    pre_num="$(printf '%s' "$pre" | grep -oE '[0-9]+$' || echo 0)"
    case "$pre" in
      alpha*) pre_val=$((pre_num)) ;;
      beta*)  pre_val=$((30 + pre_num)) ;;
      rc*)    pre_val=$((70 + pre_num)) ;;
      *)      pre_val=$((pre_num)) ;;
    esac
    [ "$pre_val" -gt 98 ] && pre_val=98
  fi
  echo $(( (maj * 1000000 + min * 10000 + pat * 100 + pre_val) * 10 + ABI_CODE ))
}
APK_VERSION_CODE="${VERSION_CODE:-$(compute_version_code "$APP_VERSION")}"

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
AR_PATH="$NDK_BIN/llvm-ar"
OUT="$ROOT/target/android/$PKG/$ABI"
rm -rf "$OUT"
mkdir -p "$OUT/dex" "$OUT/apk" "$OUT/res/mipmap-xxxhdpi" "$OUT/compiled_res"

for cur_abi in "${ABIS[@]}"; do
  case "$cur_abi" in
    arm64-v8a)   TARGET="aarch64-linux-android"; NDK_CLANG_PREFIX="aarch64-linux-android" ;;
    armeabi-v7a) TARGET="armv7-linux-androideabi"; NDK_CLANG_PREFIX="armv7a-linux-androideabi" ;;
    x86_64)      TARGET="x86_64-linux-android"; NDK_CLANG_PREFIX="x86_64-linux-android" ;;
  esac

  CC_PATH="$NDK_BIN/${NDK_CLANG_PREFIX}${MIN_API}-clang"
  TARGET_ENV="${TARGET//-/_}"
  TARGET_UPPER="$(printf '%s' "$TARGET_ENV" | tr '[:lower:]' '[:upper:]')"
  export "CC_${TARGET_ENV}=$CC_PATH"
  export "AR_${TARGET_ENV}=$AR_PATH"
  export "CARGO_TARGET_${TARGET_UPPER}_LINKER=$CC_PATH"

  echo "Building $PKG ($TARGET, $PROFILE, v$APP_VERSION)..."
  cargo build --manifest-path "$ROOT/Cargo.toml" --lib --target "$TARGET" -p "$PKG" "${CARGO_PROFILE_ARGS[@]}"

  SO_PATH="${CARGO_TARGET_DIR:-$ROOT/target}/$TARGET/$PROFILE/lib${LIB_STEM}.so"
  if [ ! -f "$SO_PATH" ]; then
    echo "Expected shared library not found: $SO_PATH" >&2
    exit 1
  fi

  mkdir -p "$OUT/apk/lib/$cur_abi"
  STAGED_SO="$OUT/apk/lib/$cur_abi/lib${LIB_STEM}.so"
  if [ -x "$NDK_BIN/llvm-strip" ]; then
    "$NDK_BIN/llvm-strip" --strip-debug -o "$STAGED_SO" "$SO_PATH"
  else
    cp "$SO_PATH" "$STAGED_SO"
  fi
done

# Locate Rune's Android Kotlin host sources matching pinned rev
RUNE_REV="$(grep -oE 'rev = "[0-9a-f]+"' "$SCRIPT_DIR/../Cargo.toml" | head -n 1 | cut -d'"' -f2 || true)"
RUNE_REV_SHORT="${RUNE_REV:0:7}"
RUNE_KOTLIN_DIR=""
if [ -n "${RUNE_SRC:-}" ] && [ -d "$RUNE_SRC/crates/rune/android/src/main/java/dev/rune" ]; then
  RUNE_KOTLIN_DIR="$RUNE_SRC/crates/rune/android/src/main/java/dev/rune"
else
  CARGO_HOME_DIR="${CARGO_HOME:-$HOME/.cargo}"
  if [ -n "$RUNE_REV_SHORT" ]; then
    RUNE_KOTLIN_DIR="$(ls -1d "$CARGO_HOME_DIR"/git/checkouts/rune-*/"${RUNE_REV_SHORT}"*/crates/rune/android/src/main/java/dev/rune 2>/dev/null | head -n 1 || true)"
  fi
  if [ -z "$RUNE_KOTLIN_DIR" ]; then
    RUNE_KOTLIN_DIR="$(ls -1d "$CARGO_HOME_DIR"/git/checkouts/rune-*/*/crates/rune/android/src/main/java/dev/rune 2>/dev/null | head -n 1 || true)"
  fi
fi
if [ -z "$RUNE_KOTLIN_DIR" ] || [ ! -d "$RUNE_KOTLIN_DIR" ]; then
  echo "Could not locate Rune Kotlin sources; set RUNE_SRC=/path/to/rune" >&2
  exit 1
fi

echo "Compiling resources & linking AndroidManifest.xml (v$APP_VERSION, code $APK_VERSION_CODE)..."
cp "$ICON_PNG" "$OUT/res/mipmap-xxxhdpi/ic_launcher.png"
"$BUILD_TOOLS/aapt2" compile --dir "$OUT/res" -o "$OUT/compiled_res/res.zip"
"$BUILD_TOOLS/aapt2" link \
  -I "$ANDROID_JAR" \
  --manifest "$SCRIPT_DIR/AndroidManifest.xml" \
  --version-name "$APP_VERSION" \
  --version-code "$APK_VERSION_CODE" \
  -o "$OUT/unaligned.apk" \
  "$OUT/compiled_res/res.zip"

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

cp "$OUT"/dex/classes*.dex "$OUT/apk/"

(
  cd "$OUT/apk"
  zip -q "$OUT/unaligned.apk" classes*.dex
  for cur_abi in "${ABIS[@]}"; do
    zip -q -0 "$OUT/unaligned.apk" "lib/$cur_abi/lib${LIB_STEM}.so"
  done
)

"$BUILD_TOOLS/zipalign" -f -P 16 4 "$OUT/unaligned.apk" "$OUT/aligned.apk"

APK="${OUT_APK:-$OUT/${PKG}-${ABI}.apk}"
mkdir -p "$(dirname "$APK")"

if [ -n "${FTC_HYDROXY_APK_KEYSTORE_PATH:-}" ] && [ -f "$FTC_HYDROXY_APK_KEYSTORE_PATH" ]; then
  echo "Signing APK with release keystore ($FTC_HYDROXY_APK_KEYSTORE_PATH)..."
  KEY_ALIAS="${FTC_HYDROXY_APK_KEY_ALIAS:-lumo}"
  "$BUILD_TOOLS/apksigner" sign \
    --v4-signing-enabled false \
    --ks "$FTC_HYDROXY_APK_KEYSTORE_PATH" \
    --ks-key-alias "$KEY_ALIAS" \
    --ks-pass "env:FTC_HYDROXY_APK_STORE_PASSWORD" \
    --key-pass "env:FTC_HYDROXY_APK_KEY_PASSWORD" \
    --out "$APK" "$OUT/aligned.apk"
else
  KEYSTORE="$OUT/debug.keystore"
  keytool -genkeypair -noprompt -keystore "$KEYSTORE" -storepass android -keypass android \
    -alias androiddebugkey -keyalg RSA -keysize 2048 -validity 10000 \
    -dname "CN=Hydroxide Debug,O=HydroxyTorrent,C=US" >/dev/null 2>&1
  "$BUILD_TOOLS/apksigner" sign --v4-signing-enabled false --ks "$KEYSTORE" --ks-pass pass:android --key-pass pass:android \
    --out "$APK" "$OUT/aligned.apk"
fi
rm -f "${APK}.idsig"

echo "Built APK: $APK"
if [ "$INSTALL" -eq 1 ]; then
  adb install -r "$APK"
  adb shell am start -n "$APP_ID/$ACTIVITY"
fi
