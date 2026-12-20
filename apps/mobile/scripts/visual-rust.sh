#!/usr/bin/env bash
# Disposable Linux/WSL preview. Never connect to the installed Mint database.
set -euo pipefail
umask 077
root=$(cd "$(dirname "$0")/../../.." && pwd)
export PATH="$(pg_config --bindir):$PATH"
for tool in initdb postgres pg_isready createdb psql redis-server ffmpeg curl; do
  command -v "$tool" >/dev/null || { echo "Missing $tool" >&2; exit 1; }
done
bin="${CARGO_TARGET_DIR:-$root/.mint-ci/target}/debug"
bin=$(realpath -m "$bin")
for service in mint-media mint-native-api; do
  [[ -x "$bin/$service" ]] || { echo "Build $service in $bin first." >&2; exit 1; }
done
work=$(mktemp -d /tmp/mint-mobile.XXXXXXXX)
pids=()
cleanup() {
  for pid in "${pids[@]}"; do kill "$pid" 2>/dev/null || true; done
  wait || true
  rm -rf -- "$work"
}
trap cleanup EXIT
trap 'exit 0' INT TERM
cd "$work"
export PGHOST="$work" PGPORT=54588 PGUSER="$(id -un)"
unset PGSERVICE PGDATABASE PGPASSWORD
initdb -D db -A peer --auth-host=reject --no-locale -E UTF8 >init.log
postgres -D db -k "$work" -h '' -p "$PGPORT" >postgres.log 2>&1 &
pids+=("$!")
for _ in {1..60}; do pg_isready -q -d postgres && break; sleep .2; done
createdb preview
psql -Xq -v ON_ERROR_STOP=1 -d preview -f "$root/services/bootstrap-rs/migrations/0000_init.sql"
mkdir music
for song in sunrise sunset; do
  frequency=329
  if [[ $song == sunset ]]; then frequency=440; fi
  ffmpeg -v error -f lavfi -i "sine=frequency=$frequency:duration=120" -ac 2 -b:a 128k "music/$song.mp3"
done
# argon2id(demo, salt "mintpreview", t=3, m=4096, p=1): the fictional preview password.
hash='$argon2id$v=19$m=4096,t=3,p=1$bWludHByZXZpZXc$hk++VpFYD6Yrd71sBNz3kY1uuBuney1UluZY8igu0n4'
if command -v argon2 >/dev/null; then hash=$(printf demo | argon2 mintpreview -id -e); fi
psql -Xq -v ON_ERROR_STOP=1 -d preview -v hash="$hash" -v dir="$work/music/" <<'SQL'
INSERT INTO users(email,name,password_hash,status,role)
VALUES ('demo@example.test','Demo',:'hash','active','user');
INSERT INTO tracks(title,artist,album,duration_sec,stage,existing_library_key,existing_file_path)
SELECT initcap(name),'Mint Ensemble','Daylight',120,'ready','mint-fs:'||name||'.mp3',:'dir'||name||'.mp3'
FROM unnest(ARRAY['sunrise','sunset']) AS name;
INSERT INTO user_tracks(user_id,track_id) SELECT users.id,tracks.id FROM users CROSS JOIN tracks;
INSERT INTO music_likes(user_id,track_id) SELECT users.id,tracks.id FROM users CROSS JOIN tracks;
SQL
redis-server --bind 127.0.0.1 --port 63888 --save '' --appendonly no >redis.log 2>&1 &
pids+=("$!")
MUSIC_DIR="$work/music" MEDIA_GRPC_LISTEN=127.0.0.1:50188 "$bin/mint-media" &
pids+=("$!")
sleep 1
for pid in "${pids[@]}"; do kill -0 "$pid"; done
env -i PATH="$PATH" USER="$PGUSER" DATABASE_URL="postgresql:///preview?host=$work&port=$PGPORT" \
  REDIS_URL=redis://127.0.0.1:63888 MEDIA_GRPC_URL=http://127.0.0.1:50188 \
  EXISTING_MUSIC_DIR="$work/music" PUBLIC_URL=http://127.0.0.1:8098 LISTEN=127.0.0.1:8098 \
  MINT_API_BROWSER_AUTH=true MINT_API_BROWSER_AUDIO=true MINT_API_PUBLIC_LIBRARY=true \
  MINT_API_BROWSER_QUEUE=true MINT_WEB_ROOT="$root/apps/web/dist" "$bin/mint-native-api" &
pids+=("$!")
for _ in {1..60}; do
  if curl -fs -o /dev/null http://127.0.0.1:8098/api/library; then
    for pid in "${pids[@]}"; do kill -0 "$pid"; done
    echo "Rust preview ready on http://127.0.0.1:8098. Stop with Ctrl+C."
    wait -n
    exit 1
  fi
  sleep .2
done
echo "Rust preview did not start." >&2
exit 1
