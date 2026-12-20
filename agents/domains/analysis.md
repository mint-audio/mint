# Audio analysis (`analysis`)

Lease ownership and cancellation must remain bounded. Use real measurements in tests; do not claim model output when only DSP is configured.

<!-- agents:generated:start — do not edit below; run `npm run agents:sync` -->

## Generated map

- **Scope:** Measured DSP, scheduling, leases, and analysis administration.
- **Read before editing:** this card (UI: also check desktop and phone layouts per DESIGN.md).
- **Imports from:** [`acquisition`](acquisition.md), [`api-contracts`](api-contracts.md), [`collections`](collections.md), [`library`](library.md), [`playback`](playback.md), [`web-shell`](web-shell.md)
- **Imported by:** [`collections`](collections.md), [`playback`](playback.md), [`web-shell`](web-shell.md)
- **Live detail:** `npm run agents -- map analysis` (exports, line counts, cross-domain import edges).

### Owned files (38)

- `apps/web/src/browser/` `analysis-admin-api.ts`, `analysis-admin-state.ts`, `analysis-admin.tsx`
- `apps/web/src/components/app/` `peek-inside.tsx`, `playback-settings.tsx`, `track-analysis.tsx`
- `apps/web/tests/` `browser-analysis-admin.e2e.mjs`
- `packages/core/src/` `analysis.ts`
- `services/analysis-rs/` `.gitignore`, `Cargo.lock`, `Cargo.toml`, `README.md`
- `services/analysis-rs/examples/` `v3_bench.rs`
- `services/analysis-rs/src/` `assembly.rs`, `backfill.rs`, `decoder.rs`, `dsp.rs`, `engine.rs`, `lib.rs`, `maintenance.rs`, `result.rs`
- `services/analysis-rs/src/v3/` `frontend.rs`, `ml.rs`, `mod.rs`, `rhythm.rs`, `sections.rs`
- `services/analysis-rs/tests/` `assembly.rs`, `coordination.rs`, `decoder.rs`, `dsp_parity.rs`, `engine.rs`, `node-schema-corpus.json`, `node-schema-parity.mjs`, `result.rs`
- `services/analysis-rs/tests/backfill_suite/` `mod.rs`
- `services/analysis-rs/tests/fixtures/node/` `analysis-dsp.mts`, `analysis-engine.mts`
- `services/analysis-rs/tests/maintenance_suite/` `mod.rs`

### Validate

No owned automated tests; add focused tests with behavior changes.

```bash
npm run typecheck -w @mint/web
npm run typecheck -w @mint/core
cargo test --locked --manifest-path services/analysis-rs/Cargo.toml
```

> Changing owned `packages/*` files affects every consumer: run root `npm run typecheck` (`npm run agents -- affected` does this automatically).

<!-- agents:generated:end -->
