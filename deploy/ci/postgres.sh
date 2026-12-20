#!/usr/bin/env bash
# Start an isolated, loopback-only PostgreSQL fixture on the ephemeral CI runner.
set -euo pipefail

port=$1
shift
[[ "$port" =~ ^[0-9]{5}$ ]]
state="$PWD/.mint-ci/postgres-$port"
mkdir -p "$PWD/.mint-ci"
mkdir -m 700 "$state"
export PGHOST=127.0.0.1 PGPORT="$port" PGUSER=mint PGPASSWORD=fixture-only
umask 077
printf '%s' "$PGPASSWORD" > "$state/password"
pg_bin=$(pg_config --bindir)
"$pg_bin/initdb" -D "$state/data" --username="$PGUSER" --pwfile="$state/password" --auth=scram-sha-256
"$pg_bin/pg_ctl" -D "$state/data" -o "-h 127.0.0.1 -p $port -k '$state'" -l "$state/postgres.log" -w start
for database in "$@"; do
  "$pg_bin/createdb" "$database"
done
{
  printf 'PGHOST=%s\nPGPORT=%s\nPGUSER=%s\nPGPASSWORD=%s\n' "$PGHOST" "$PGPORT" "$PGUSER" "$PGPASSWORD"
  printf 'CI_PG_PASSWORD_FILE=%s\n' "$state/password"
} >> "$GITHUB_ENV"
