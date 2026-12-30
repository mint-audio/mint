# Mint launcher and CI (`deploy`)

The launcher is the only supported installation. Keep service listeners private and never change or deploy live state without authorization.

`backup.rs` owns copies of the data. Nothing may drop a live database: load a copy beside it, swap names, and drop the old one only once it is saved to a file. `mint restore --settings` also takes `mint.toml` (a move to a new computer), except what belongs to the machine: ports, tools and a music folder that isn't there. The nightly status file (`MINT_BACKUP_STATUS`) feeds the Health page. So does `run/server-status.json`, which `health.rs` writes for the supervisor; the page's only way back is an empty `run/update-request` file, so a browser can never choose what gets installed.

`data/app` (`MINT_APP_DIR`) holds the Android app that `GET /api/app` describes and `/api/app/android` serves to anyone, signed in or not. The build number in its file name decides what is newer. With `updates.android_app` or `updates.windows_app` on, the launcher (`apps.rs`) makes these files itself after an update that changed the app: it runs `apps/mobile/build-apk.sh` and `apps/desktop/build.sh` with `--out` in the worktree `build/apps`, as a background job (`mint apps run`), and only then puts the result in `data/app`. That is the only way to offer an app; the scripts can't. Nothing tries the app: test before you push. `run/server-status.json` carries the state as `apps`.

The terminal screens draw from `App` only. Long work goes through `run_job`; a question that comes back from it waits on its own tab, so keys typed elsewhere never answer it.

`stem.rs` connects Mint with Stem, for [docs/stem.md](../../docs/stem.md). Its secret is in `config/stem-secret.json`, never in `mint.toml`, `mint.env`, a backup, an argument or a log. Only a whole connection reaches mintd, which refuses to start with half of one. A new Mint is asked once; one that ran before never is. Whatever saves settings has to keep `[stem]` as it is on disk.

<!-- agents:generated:start — do not edit below; run `npm run agents:sync` -->

## Generated map

- **Scope:** Launcher, Linux installer, standalone releases, and CI.
- **Read before editing:** [docs/self-hosting.md](../../docs/self-hosting.md).
- **Imports from:** none
- **Imported by:** none
- **Live detail:** `npm run agents -- map deploy` (exports, line counts, cross-domain import edges).

### Owned files (48)

- `./` `.gitleaks.toml`, `run-local.sh`
- `.github/workflows/` `ci.yml`, `ios-eas.yml`, `worker-release.yml`
- `deploy/ci/` `launcher-smoke.sh`, `postgres.sh`
- `deploy/local/` `run-local.test.mjs`
- `docs/` `self-hosting.md`
- `scripts/` `check-core.sh`
- `services/mint-launcher/` `.gitignore`, `Cargo.lock`, `Cargo.toml`
- `services/mint-launcher/examples/` `fake-plugin.rs`
- `services/mint-launcher/src/` `android.rs`, `apps.rs`, `assistant.rs`, `backup.rs`, `billing.rs`, `builder.rs`, `config.rs`, `deps.rs`, `game.rs`, `github.rs`, `health.rs`, `installs.rs`, `lib.rs`, `main.rs`, `moved.rs`, `paths.rs`, `plugins.rs`, `proc.rs`, `report.rs`, `services.rs`, `source_build.rs`, `sources.rs`, `starter.rs`, `stem.rs`, `supervisor.rs`, `systemd.rs`, `tunnel.rs`, `update.rs`
- `services/mint-launcher/src/tui/` `app.rs`, `mod.rs`, `plugins.rs`, `ui.rs`
- `services/mint-launcher/tests/` `plugins.rs`, `stem.rs`

### Validate

Owned tests: 1.

```bash
node --test deploy/local/run-local.test.mjs
bash -n run-local.sh && node --test deploy/local/run-local.test.mjs
cargo test --locked --manifest-path services/mint-launcher/Cargo.toml
npm run check:core
```

<!-- agents:generated:end -->
