#!/usr/bin/env bash
# Build the Windows installer of the Mint app, on Linux or in WSL.
#
#   ./build.sh             the installer, in dist/
#   ./build.sh --out DIR   put it there instead, with its signature
#   ./build.sh --page      only the page inside it, for `npm start`
#
# This is for trying a build by hand. The Mint server builds and offers the app itself (mint apps).
#
# Updates are signed with a key kept outside the repository (default ~/.config/mint/desktop-update.key, created on
# first run). Keep that file: installed apps only take updates signed with it.
set -euo pipefail
# Should it still want more than half of the memory, only this build stops, not the computer.
if [ -z "${MINT_APP_LIMITED:-}" ] && systemd-run --user --scope --quiet true 2>/dev/null; then
  exec env MINT_APP_LIMITED=1 systemd-run --user --scope --quiet -p MemoryMax=55% -p MemorySwapMax=0 -p CPUWeight=20 "$BASH" "$0" "$@"
fi

page=0 out=
while [ $# -gt 0 ]; do
  case "$1" in
    --out) [ -n "${2:-}" ] || { echo "--out needs a folder" >&2; exit 2; }; out="$(realpath -m "$2")"; shift ;;
    --page) page=1 ;;
    -h|--help) sed -n '2,11p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "Unknown option: $1 (see --help)" >&2; exit 2 ;;
  esac
  shift
done
cd "$(dirname "$0")"
for folder in . ../mobile; do
  [ "$folder/node_modules/.package-lock.json" -nt "$folder/package-lock.json" ] || (cd "$folder" && npm ci --include=dev --no-audit --no-fund)
done

key="${MINT_DESKTOP_KEY:-$HOME/.config/mint/desktop-update.key}"
# The launcher says which version this is; by hand it is the last tag, or else what package.json says.
version="${MINT_APP_VERSION:-$(git describe --tags 2>/dev/null | sed -nE 's/^v?([0-9]+\.[0-9]+\.[0-9]+).*/\1/p' || true)}"
[ -n "$version" ] || version="$(node -p "require('../../package.json').version")"
release="${MINT_APP_RELEASE:-$(git rev-parse --short=12 HEAD 2>/dev/null || echo unknown)}"
# Minutes since 1970: every build is newer than the last.
build="${MINT_APP_BUILD:-$(($(date +%s) / 60))}"
export EXPO_PUBLIC_MINT_RELEASE="$release" EXPO_NO_TELEMETRY=1 NODE_ENV=production
echo "Building the page"
rm -rf page
# Without Metro's cache, which keeps the commit of the build that first compiled a file.
(cd ../mobile && npx expo export --clear --platform web --output-dir ../desktop/page >/dev/null)
# The part of Sing that finds the singer in an ordinary song runs beside the page, as in the web player.
npx esbuild ../web/src/lib/voice-worklet.ts --outfile=page/voice.js --bundle --minify --format=esm --target=es2022 --log-level=warning
mkdir -p page/fonts && cp node_modules/@fontsource-variable/figtree/files/figtree-latin{,-ext}-wght-normal.woff2 page/fonts/
node scripts/sign.mjs about "$key" "$build" "$release" > build.json
[ "$page" = 1 ] && exit 0

echo "Building the installer"
rm -rf dist
node scripts/pack.mjs "$version"
out="${out:-$PWD/dist}"
mkdir -p "$out"
installer="$out/mint-$version-$build.exe"
mv dist/mint-setup.exe "$installer"
node scripts/sign.mjs file "$key" "$build" "$installer" > "$installer.sig"
echo "Installer: $installer ($(du -h "$installer" | cut -f1))"
