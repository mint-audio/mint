#!/usr/bin/env bash
# Build an installable release APK of the Mint app for any Android 7+ device.
#
#   ./build-apk.sh            release APK for 64-bit and 32-bit ARM and x86_64 (phones, TVs, Chromebooks, emulators)
#   ./build-apk.sh --arm64    only 64-bit ARM: builds faster at half the size, but other devices refuse it
#   ./build-apk.sh --clean    regenerate the native android/ project from app.json first
#   ./build-apk.sh --out DIR  put it there instead of in dist/android
#   ./build-apk.sh --install  install on the USB/Wi-Fi debugging phone with adb afterwards
#
# This is for trying a build by hand. The Mint server builds and offers the app itself (mint apps).
#
# The APK is signed with a release key kept outside the repository (default
# ~/.config/mint/android-release.keystore, created on first run). Keep that file: Android only
# installs an update over an existing app when it is signed with the same key.
set -euo pipefail
# Should it still want more than half of the memory, only this build stops, not the computer.
if [ -z "${MINT_APP_LIMITED:-}" ] && systemd-run --user --scope --quiet true 2>/dev/null; then
  exec env MINT_APP_LIMITED=1 systemd-run --user --scope --quiet -p MemoryMax=55% -p MemorySwapMax=0 -p CPUWeight=20 "$BASH" "$0" "$@"
fi

abis=armeabi-v7a,arm64-v8a,x86_64 clean=0 install=0 out=
while [ $# -gt 0 ]; do
  case "$1" in
    --arm64) abis=arm64-v8a ;;
    --clean) clean=1 ;;
    --install) install=1 ;;
    --out) [ -n "${2:-}" ] || { echo "--out needs a folder" >&2; exit 2; }; out="$(realpath -m "$2")"; shift ;;
    -h|--help) sed -n '2,14p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "Unknown option: $1 (see --help)" >&2; exit 2 ;;
  esac
  shift
done
cd "$(dirname "$0")"

# Toolchain: honour ANDROID_HOME/JAVA_HOME, else the SDK and JDK under ~/Android.
export ANDROID_HOME="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Android/Sdk}}"
export ANDROID_SDK_ROOT="$ANDROID_HOME"
if [ -z "${JAVA_HOME:-}" ] && [ -x "$HOME/Android/jdk/bin/java" ]; then export JAVA_HOME="$HOME/Android/jdk"; fi
[ -n "${JAVA_HOME:-}" ] && export PATH="$JAVA_HOME/bin:$PATH"
export PATH="$ANDROID_HOME/platform-tools:$PATH" EXPO_NO_TELEMETRY=1 NODE_ENV=production
[ -d "$ANDROID_HOME/platforms" ] || { echo "Android SDK not found at $ANDROID_HOME (set ANDROID_HOME)." >&2; exit 1; }
command -v java >/dev/null || { echo "Java 17+ not found (set JAVA_HOME)." >&2; exit 1; }

# Release key, created once. Passwords live beside it, readable only by you.
keydir="${MINT_ANDROID_KEY_DIR:-$HOME/.config/mint}"
keystore="$keydir/android-release.keystore" secret="$keydir/android-release.password"
if [ ! -f "$keystore" ]; then
  echo "Creating the release signing key at $keystore"
  mkdir -p "$keydir" && chmod 700 "$keydir"
  (umask 077; head -c 24 /dev/urandom | base64 | tr -d '/+=' > "$secret")
  keytool -genkeypair -v -keystore "$keystore" -alias mint -keyalg RSA -keysize 4096 -validity 10000 \
    -storepass:file "$secret" -keypass:file "$secret" -dname "CN=Mint, O=Mint" >/dev/null 2>&1
  chmod 600 "$keystore"
fi
password="$(cat "$secret")"

[ node_modules/.package-lock.json -nt package-lock.json ] || npm ci --include=dev --no-audit --no-fund

# The native project is made from these, so it is made again when one of them changed.
made_from="$(find app.json package-lock.json icon.png assets plugins -type f -print0 | sort -z | xargs -0 sha256sum | sha256sum)"
if [ "$clean" = 1 ] || [ "$(cat android/.made-from 2>/dev/null)" != "$made_from" ]; then
  echo "Generating the native Android project"
  CI=1 npx expo prebuild --platform android --no-install --clean
  echo "$made_from" > android/.made-from
fi

# The launcher says which version this is; by hand it is the last tag, or else what package.json says.
version="${MINT_APP_VERSION:-$(git describe --tags 2>/dev/null | sed -nE 's/^v?([0-9]+\.[0-9]+\.[0-9]+).*/\1/p' || true)}"
[ -n "$version" ] || version="$(node -p "require('../../package.json').version")"
# Error reports name the commit they came from.
export EXPO_PUBLIC_MINT_RELEASE="${MINT_APP_RELEASE:-$(git rev-parse --short=12 HEAD 2>/dev/null || echo unknown)}"
# Minutes since 1970: every build is newer than the last, to Android and to the app itself.
build="${MINT_APP_BUILD:-$(($(date +%s) / 60))}"
export EXPO_PUBLIC_MINT_BUILD="$build"
sed -i -E "s/^( *versionCode )[0-9]+$/\1$build/; s/^( *versionName ).*/\1\"$version\"/" android/app/build.gradle
grep -q "versionCode $build$" android/app/build.gradle && grep -qF "versionName \"$version\"" android/app/build.gradle ||
  { echo "Could not set the version in android/app/build.gradle" >&2; exit 1; }
echo "Checking the release bundle"
node scripts/check-bundle.cjs
# Metro keeps the commit of the build that first compiled a file, so start without its cache.
rm -rf "${TMPDIR:-/tmp}/metro-cache"
# Gradle doesn't see these variables change and would keep a bundle that still has the last build's number.
rm -rf android/app/build/generated/assets android/app/build/generated/sourcemaps

# About 4 GB of memory per worker, and never more than two: compiling on every core can take the whole machine down.
workers=$(awk '/MemAvailable/ { n = int($2 / 4000000); print (n < 1 ? 1 : n > 2 ? 2 : n) }' /proc/meminfo 2>/dev/null || echo 1)
export CMAKE_BUILD_PARALLEL_LEVEL="$workers"
# The C++ compilers Gradle starts ignore that and count processors instead.
few=(); command -v taskset >/dev/null && few=(taskset -c "0-$workers")
echo "Building the release APK ($abis, $workers workers)"
(cd android && "${few[@]}" ./gradlew assembleRelease --no-daemon -q --max-workers="$workers" \
  -PreactNativeArchitectures="$abis" \
  -Pandroid.injected.signing.store.file="$keystore" \
  -Pandroid.injected.signing.store.password="$password" \
  -Pandroid.injected.signing.key.alias=mint \
  -Pandroid.injected.signing.key.password="$password")

out="${out:-$PWD/dist/android}"
mkdir -p "$out"
apk="$out/mint-$version-$build.apk"
cp android/app/build/outputs/apk/release/app-release.apk "$apk"
echo "APK: $apk ($(du -h "$apk" | cut -f1))"

if [ "$install" = 1 ]; then
  adb install -r "$apk"
fi
