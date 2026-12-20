#!/bin/sh
# Mint worker installer. Usage: curl -fsSL {{SERVER}}/install.sh | MINT_INVITE=<code> sh
set -eu

SERVER="{{SERVER}}"
DIR="${MINT_WORKER_HOME:-$HOME/.mint-worker}"

say() { printf '%s\n' "$*"; }
die() { printf 'Error: %s\n' "$*" >&2; exit 1; }

[ -n "${MINT_INVITE:-}" ] || die "set MINT_INVITE to the invite code from your Mint admin, e.g. MINT_INVITE=mintw1.… sh"
command -v curl >/dev/null 2>&1 || die "curl is required"

case "$(uname -s)" in
  Linux) os=linux ;;
  Darwin) os=macos ;;
  *) die "unsupported system $(uname -s); on Windows use install.ps1" ;;
esac
case "$(uname -m)" in
  x86_64|amd64) arch=x86_64 ;;
  aarch64|arm64) arch=aarch64 ;;
  *) die "unsupported CPU $(uname -m)" ;;
esac
target="$os-$arch"

mkdir -p "$DIR"
say "Downloading Mint worker ($target)…"
curl -fL --proto '=https,http' --retry 3 -o "$DIR/mint-worker.part" "$SERVER/api/agent/v1/download/$target" \
  || die "download failed from $SERVER"
chmod 755 "$DIR/mint-worker.part"
"$DIR/mint-worker.part" --version >/dev/null 2>&1 || { rm -f "$DIR/mint-worker.part"; die "the downloaded worker does not run on this machine"; }
mv -f "$DIR/mint-worker.part" "$DIR/mint-worker"

"$DIR/mint-worker" join "$MINT_INVITE"
if "$DIR/mint-worker" install-service; then
  say "All set! The worker is running and will start automatically."
else
  say "Autostart is not available here; starting the worker in the background."
  nohup "$DIR/mint-worker" run >"$DIR/worker.log" 2>&1 &
  say "Started (log: $DIR/worker.log). Re-run this installer after a reboot, or use: $DIR/mint-worker run"
fi
say "To help with songs too, choose a plugin for it:"
say "  $DIR/mint-worker plugins add <address of a source>"
say "  $DIR/mint-worker plugins"
