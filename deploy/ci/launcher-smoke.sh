#!/usr/bin/env bash
set -euo pipefail
umask 077

state="$PWD/.mint-ci/launcher"
mkdir -p "$PWD/.mint-ci"
mkdir -m 700 "$state"
export MINT_HOME="$state/home" MINT_CHANNEL=develop MINT_UPDATE_REMOTE="$state/upstream.git"
# Nothing here may depend on the internet.
export MINT_FREE_MUSIC_SOURCE=off
mkdir -p "$MINT_HOME/config" "$state/scratch"
export TMPDIR="$state/scratch"
git clone --bare --no-local "$PWD" "$MINT_UPDATE_REMOTE"
git --git-dir "$MINT_UPDATE_REMOTE" update-ref refs/heads/develop "$(git rev-parse HEAD)"
git clone --branch develop "$MINT_UPDATE_REMOTE" "$MINT_HOME/src"

ports=$(node --input-type=module <<'EOF'
import { createServer } from "node:net";
import { once } from "node:events";

const listeners = [];
for (let i = 0; i < 7; i++) {
  const listener = createServer().listen(0, "127.0.0.1");
  await once(listener, "listening");
  listeners.push(listener);
}
console.log(listeners.map(listener => listener.address().port).join(" "));
for (const listener of listeners) listener.close();
EOF
)
read -r web postgres redis media api realtime catalog <<< "$ports"
export MINT_SMOKE_ORIGIN="http://127.0.0.1:$web"

cat > "$MINT_HOME/config/mint.toml" <<EOF
[server]
bind = "127.0.0.1"
port = $web
public_url = "$MINT_SMOKE_ORIGIN"

[ports]
postgres = $postgres
redis = $redis
media = $media
api = $api
realtime = $realtime
catalog = $catalog

[features]
imports = false
EOF

launcher="$1"
stop() { "$launcher" --home "$MINT_HOME" stop; }
trap stop EXIT

# The first install builds the exact checked-out commit and writes the generated password
# to stdout. Keep that transcript private; diagnostics here never print it.
"$launcher" --home "$MINT_HOME" start > "$state/start.log"
cmp -s "$MINT_HOME/current/release.json" "$MINT_HOME/releases/$(git rev-parse HEAD)/release.json"
test "$(stat -c '%a' "$MINT_HOME/config/admin-password")" = 600
"$launcher" --home "$MINT_HOME" status

node --input-type=module <<'EOF'
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";

const origin = process.env.MINT_SMOKE_ORIGIN;
const request = (path, init = {}) => fetch(`${origin}${path}`, { signal: AbortSignal.timeout(10000), ...init });
const page = await request("/login");
assert.equal(page.status, 200);
const asset = (await page.text()).match(/src="(\/assets\/app-[^"]+\.js)"/)?.[1];
assert.ok(asset, "launcher serves the built browser shell");
assert.equal((await request(asset)).status, 200);
assert.equal((await request("/api/browser-auth/session")).status, 401);
const response = await request("/api/browser-auth/login", {
  method: "POST",
  headers: { origin, "content-type": "application/json" },
  body: JSON.stringify({
    email: "admin@mint.local",
    password: (await readFile(`${process.env.MINT_HOME}/config/admin-password`, "utf8")).trim(),
  }),
});
assert.equal(response.status, 200);
const cookie = response.headers.get("set-cookie")?.split(";", 1)[0];
assert.ok(cookie, "fresh admin can sign in");
assert.equal((await request("/api/browser-auth/session", { headers: { cookie } })).status, 200);
const ticket = await request("/api/realtime/ticket", { headers: { origin, cookie } });
assert.equal(ticket.status, 200);
assert.equal(typeof (await ticket.json()).ticket, "string", "proxy routes realtime tickets to Rust");
EOF

stop
"$launcher" --home "$MINT_HOME" start --no-build > "$state/restart.log"
"$launcher" --home "$MINT_HOME" status

# A backup of the running server goes back in, and Mint comes up on the restored databases.
"$launcher" --home "$MINT_HOME" backup
"$launcher" --home "$MINT_HOME" restore --yes > "$state/restore.log"
"$launcher" --home "$MINT_HOME" status
