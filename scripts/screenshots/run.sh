#!/usr/bin/env bash
# Takes the pictures in docs/screenshots and apps/web/public/landing on a Mint of its own.
#
#   npm run screenshots                    # new scratch server, pictures, then it is gone
#   npm run screenshots -- --keep          # leaves the scratch server's folder (and says where)
#   npm run screenshots -- --home DIR      # reuses a folder from --keep: no new build unless the code changed
#   npm run screenshots -- --home DIR --only web-home,app-lyrics
#   npm run screenshots -- --home DIR --up # starts and fills it, takes no pictures, leaves it running
#
# The front page (landing, landing-phone) shows the pictures that were there when the server was built, so run it
# again with --home DIR --only landing,landing-phone once the others have changed.
#
# The server is built from what is in this folder now, committed or not. It runs on free ports, in a
# folder of its own, with the Free music plugin and nothing else. It never touches ~/mint-server.
# Not part of CI: it needs the internet for Free music's songs.
set -euo pipefail
umask 077

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
here="$repo/scripts/screenshots"
say() { printf '\033[1;32m==>\033[0m %s\n' "$*" >&2; }
die() { printf '\033[1;31merror:\033[0m %s\n' "$*" >&2; exit 1; }

work="" keep=0 only="" up=0
while (($#)); do
  case "$1" in
    --home) [[ $# -ge 2 ]] || die "--home needs a folder"; work="$2"; keep=1; shift 2 ;;
    --keep) keep=1; shift ;;
    --up) up=1; keep=1; shift ;;
    --only) [[ $# -ge 2 ]] || die "--only needs picture names"; only="$2"; shift 2 ;;
    -h | --help) sed -n '2,15p' "$0"; exit 0 ;;
    *) die "unknown option: $1" ;;
  esac
done

made=0 finished=0
if [[ -z "$work" ]]; then
  work="$(mktemp -d "${TMPDIR:-/tmp}/mint-screenshots.XXXXXX")"
  made=1
fi
mkdir -p "$work"
work="$(cd "$work" && pwd -P)"
# A real server's folder is never used, not even by mistake.
real="$(cd "$HOME" && pwd -P)/mint-server"
case "$work/" in "$real/"* | "$HOME/mint-server/"*) die "refusing to use $work: that is a real Mint's folder" ;; esac
[[ -e "$work/config/mint.env" || -e "$work/current" ]] && die "$work looks like a Mint home; give the folder that holds it"
touch "$work/.mint-screenshots"

home="$work/home"
upstream="$work/upstream.git"
mkdir -p "$work/scratch" "$home/config"
export TMPDIR="$work/scratch" MINT_HOME="$home" MINT_CHANNEL=develop MINT_UPDATE_REMOTE="$upstream"
# Only the Free music plugin, from its usual address or a signed folder given as "ADDRESS KEY".
if [[ "${MINT_FREE_MUSIC_SOURCE:-}" == off ]]; then die "the pictures need the Free music plugin"; fi
launcher="$work/bin/mint"

stop() {
  local status=$?
  if ((up && finished)); then
    say "Running at $(sed -n 's/^public_url = "\(.*\)"/\1/p' "$home/config/mint.toml"); stop it with: $launcher --home $home stop"
    exit 0
  fi
  if [[ -x "$launcher" && -f "$home/config/mint.toml" ]]; then "$launcher" --home "$home" stop >/dev/null 2>&1 || true; fi
  if ((keep)); then
    say "The scratch server's folder stays: $work (again with --home $work)"
  elif ((made)) && [[ -f "$work/.mint-screenshots" && "$work" == */mint-screenshots.* ]]; then
    rm -rf -- "$work"
  fi
  exit "$status"
}
trap stop EXIT

# This folder as it is now, as the one commit of the update source. Nothing is written to this repository.
say "Taking what is in $repo now as the code to build"
[[ -d "$upstream" ]] || git init -q --bare "$upstream"
git --git-dir "$upstream" fetch -q "$repo" HEAD
index="$work/scratch/index"
rm -f "$index"
snapshot() { GIT_DIR="$upstream" GIT_WORK_TREE="$repo" GIT_INDEX_FILE="$index" git -C "$repo" "$@"; }
snapshot read-tree FETCH_HEAD
snapshot add -A
tree=$(snapshot write-tree)
commit=$(GIT_AUTHOR_NAME=screenshots GIT_AUTHOR_EMAIL=screenshots@example.test GIT_AUTHOR_DATE="2000-01-01T00:00:00Z" \
  GIT_COMMITTER_NAME=screenshots GIT_COMMITTER_EMAIL=screenshots@example.test GIT_COMMITTER_DATE="2000-01-01T00:00:00Z" \
  git --git-dir "$upstream" commit-tree "$tree" -p FETCH_HEAD -m "What the screenshots show")
git --git-dir "$upstream" update-ref refs/heads/develop "$commit"
[[ -d "$home/src" ]] || git clone -q --branch develop "$upstream" "$home/src"

if [[ ! -x "$launcher" || -n "$(find "$repo/services/mint-launcher/src" "$repo/services/mint-launcher/Cargo.toml" -newer "$launcher" -print -quit)" ]]; then
  say "Building the launcher"
  [[ -d "$HOME/.cargo/bin" ]] && PATH="$HOME/.cargo/bin:$PATH"
  CARGO_TARGET_DIR="$work/launcher-target" cargo build -q --release --locked --manifest-path "$repo/services/mint-launcher/Cargo.toml"
  mkdir -p "$work/bin"
  install -m 0755 "$work/launcher-target/release/mint" "$launcher"
fi

if [[ ! -f "$home/config/mint.toml" ]]; then
  ports=$(node --input-type=module <<'EOF'
import { createServer } from "node:net";
import { once } from "node:events";
const listeners = [];
for (let i = 0; i < 7; i++) {
  const listener = createServer().listen(0, "127.0.0.1");
  await once(listener, "listening");
  listeners.push(listener);
}
console.log(listeners.map((listener) => listener.address().port).join(" "));
for (const listener of listeners) listener.close();
EOF
  )
  read -r web postgres redis media api realtime catalog <<< "$ports"
  cat > "$home/config/mint.toml" <<EOF
[server]
bind = "127.0.0.1"
port = $web
public_url = "http://127.0.0.1:$web"

[ports]
postgres = $postgres
redis = $redis
media = $media
api = $api
realtime = $realtime
catalog = $catalog

[updates]
auto_update = "off"
EOF
fi
origin="$(sed -n 's/^public_url = "\(.*\)"/\1/p' "$home/config/mint.toml")"

say "Starting the scratch server at $origin (the first build takes a while)"
if [[ -e "$home/current" ]]; then
  "$launcher" --home "$home" update > "$work/update.log" 2>&1 || { tail -n 30 "$work/update.log" >&2; die "the update failed"; }
fi
"$launcher" --home "$home" start > "$work/start.log" 2>&1 || { grep -v -i password "$work/start.log" | tail -n 30 >&2; die "the scratch server didn't start"; }

export MINT_SHOTS_ORIGIN="$origin" MINT_SHOTS_PASSWORD_FILE="$home/config/admin-password" MINT_SHOTS_STATE="$work/state.json" MINT_SHOTS_ONLY="$only"
export MINT_SHOTS_PAGE="$work/page" MINT_SHOTS_TYPE="$work/type/node_modules/@fontsource-variable/roboto/files"
export MINT_SHOTS_ADMIN="$("$launcher" --home "$home" status | sed -n 's/^Admin: \([^ ]*\).*/\1/p')"
node "$here/seed.mjs"

if ((!up)); then
  [[ -d "$repo/node_modules" ]] || (cd "$repo" && ONNXRUNTIME_NODE_INSTALL_CUDA=skip npm ci --no-audit --no-fund >/dev/null)
  [[ -d "$repo/apps/mobile/node_modules" ]] || (cd "$repo/apps/mobile" && npm ci --include=dev --no-audit --no-fund >/dev/null)
  # The phone app and the Windows app are the same page. Roboto is Android's typeface, so it is only needed here.
  if [[ ! -f "$work/page/index.html" || -n "$(find "$repo/apps/mobile"/{App.tsx,app.json,src,scripts/web} "$repo/packages" "$repo/apps/web/src/lib" -newer "$work/page/index.html" -type f -not -path '*/node_modules/*' -print -quit)" ]]; then
    say "Building the app's page"
    (cd "$repo/apps/mobile" && EXPO_NO_TELEMETRY=1 NODE_ENV=production npx expo export --clear --platform web --output-dir "$work/page" > "$work/page.log" 2>&1) || { tail -n 30 "$work/page.log" >&2; die "the app's page didn't build"; }
  fi
  [[ -d "$MINT_SHOTS_TYPE" ]] || npm install --prefix "$work/type" --ignore-scripts --no-audit --no-fund --no-save @fontsource-variable/roboto@5.3.1 >/dev/null
  node "$here/shots.mjs"
fi
finished=1
