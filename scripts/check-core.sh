#!/usr/bin/env bash
# Checks that Mint stands on its own: copies what belongs to the repository, looks for anything that needs
# the code of a plugin or names a music source, runs agents:check, and compiles every service. Builds in .mint-ci/core-target, or
# where MINT_CORE_TARGET_DIR says.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
export CARGO_TARGET_DIR="${MINT_CORE_TARGET_DIR:-$PWD/.mint-ci/core-target}"

copy="$(mktemp -d "${TMPDIR:-/tmp}/mint-core-XXXXXX")"
trap 'rm -rf -- "${copy:?}"' EXIT
git ls-files -z --cached --others --exclude-standard |
  while IFS= read -r -d '' file; do [[ ! -e "$file" ]] || printf '%s\0' "$file"; done |
  tar --null --files-from=- --create --file=- | tar --extract --file=- --directory="$copy"
cd "$copy"

if [[ -e plugins ]]; then
  echo "Plugins have repositories of their own (docs/plugins.md)." >&2
  exit 1
fi
if grep -rnE 'mint-ytdl|mint-ytmusic|mint-plugin-|\.\./plugins/' --include=Cargo.toml --include=Cargo.lock .; then
  echo "Mint needs the code of a plugin (above)." >&2
  exit 1
fi
if grep -rnE 'plugins/youtube|mint_ytdl::|mint_ytmusic::' services packages apps deploy run-local.sh package.json \
  --include='*.rs' --include='*.ts' --include='*.tsx' --include='*.mjs' --include='*.sh' --include='*.json' --include='*.toml'; then
  echo "Mint names code of a plugin (above)." >&2
  exit 1
fi
git init --quiet && git add --all
# Mint names no music source of its own: plugins say what they are called (DESIGN.md). Left on purpose: the
# database's history, the words of the plugin contract, the old program the worker deletes,
# tests that make sure the name stays out of the apps, and this check.
kept=(
  ':(exclude)services/bootstrap-rs/migrations/'
  ':(exclude)services/plugin-rs/src/wire.rs'
  ':(exclude)services/worker-rs/src/tools.rs'
  ':(exclude)services/worker-rs/tests/volunteer.rs'
  ':(exclude)apps/web/src/browser/sources.test.tsx'
  ':(exclude)apps/web/tests/static-browser.test.ts'
  ':(exclude)scripts/check-core.sh'
)
if git grep -nIE '(^|[^A-Za-z0-9_])YouTube([^A-Za-z0-9_]|$)|yt-dlp' -- . "${kept[@]}"; then
  echo "Mint names a music source above. Use the name its plugin gives, or add the file to the list in scripts/check-core.sh." >&2
  exit 1
fi
node scripts/agents/cli.mjs check --quiet
for manifest in services/*/Cargo.toml; do
  # A copy without a lock file, built with those that use it.
  [[ "$manifest" != services/link-rs/* ]] || continue
  echo "==> $manifest"
  cargo metadata --locked --format-version 1 --manifest-path "$manifest" >/dev/null
  cargo check --locked --quiet --all-targets --manifest-path "$manifest"
done
echo "Mint builds on its own."
