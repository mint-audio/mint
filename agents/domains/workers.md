# Rust remote workers (`workers`)

Worker credentials and leases are scoped. Validate output before accepting it; an optional worker outage must not prevent ordinary playback.

<!-- agents:generated:start — do not edit below; run `npm run agents:sync` -->

## Generated map

- **Scope:** Volunteer acquisition and analysis worker protocol and integration.
- **Read before editing:** [services/worker-rs/README.md](../../services/worker-rs/README.md) (UI: also check desktop and phone layouts per DESIGN.md).
- **Imports from:** [`acquisition`](acquisition.md), [`api-contracts`](api-contracts.md), [`collections`](collections.md), [`web-shell`](web-shell.md)
- **Imported by:** [`web-shell`](web-shell.md)
- **Live detail:** `npm run agents -- map workers` (exports, line counts, cross-domain import edges).

### Owned files (29)

- `apps/web/src/browser/` `workers-admin-api.ts`, `workers-admin-state.ts`, `workers-admin.tsx`
- `apps/web/tests/` `workers-admin.test.ts`
- `services/api-rs/src/` `volunteers.rs`
- `services/api-rs/src/volunteers/` `questions.rs`
- `services/pipeline-rs/src/acquisition/` `volunteer.rs`
- `services/worker-rs/` `.gitignore`, `Cargo.lock`, `Cargo.toml`, `README.md`
- `services/worker-rs/examples/` `tiny-plugin.rs`
- `services/worker-rs/install/` `install.ps1`, `install.sh`
- `services/worker-rs/src/` `analysis.rs`, `api.rs`, `config.rs`, `host.rs`, `job.rs`, `limits.rs`, `main.rs`, `offers.rs`, `plugins.rs`, `service.rs`, `songs.rs`, `tools.rs`, `update.rs`, `worker.rs`
- `services/worker-rs/tests/` `volunteer.rs`

### Validate

Owned tests: 1.

```bash
npm run typecheck -w @mint/web
npm exec -w @mint/web -- tsx --test --test-force-exit tests/workers-admin.test.ts
cargo test --locked --manifest-path services/worker-rs/Cargo.toml
```

<!-- agents:generated:end -->
