# Acquisition (`acquisition`)

Only approved requests with verified source identity can acquire. Preserve user-facing priority and keep files in their configured storage. Ask `storage.rs` before writing anything large there: downloads pause while the drive is nearly full. `tidy.rs` queues songs whose file has gone and deletes replaced files; it must never act on a folder that looks unplugged, nor delete a file of a song it doesn't know.

A failure that may pass gets its quick attempts, then `acquisition_jobs.retry_at` tries it again after 1 hour, 6 hours and daily for about a week; the song shows as failed meanwhile. `tracks.error` is the reason for administrators; listeners only get plain words.

Claim order: songs asked for one by one, then `bulk` songs (imports and retries) with a turn each for the people waiting, then `background` library growth. Playing a song clears both flags.

An administrator can pick another version of a song (`song_admin.rs`, `pick_version_in`). The pick waits in `acquisition_jobs.swap_source`; `swap_one` downloads it, then replaces the audio and keeps the track ID, likes and playlists. `swap_error` says why one was refused. Removing songs is in `song_admin.rs` too: only Mint's own downloads, never music folders or uploads, and queues are renumbered.

<!-- agents:generated:start — do not edit below; run `npm run agents:sync` -->

## Generated map

- **Scope:** Explicit member requests, matching, and Rust acquisition jobs.
- **Read before editing:** this card (UI: also check desktop and phone layouts per DESIGN.md).
- **Imports from:** [`api-contracts`](api-contracts.md), [`collections`](collections.md), [`playback`](playback.md), [`realtime`](realtime.md), [`web-shell`](web-shell.md)
- **Imported by:** [`analysis`](analysis.md), [`collections`](collections.md), [`playback`](playback.md), [`realtime`](realtime.md), [`web-shell`](web-shell.md), [`workers`](workers.md)
- **Live detail:** `npm run agents -- map acquisition` (exports, line counts, cross-domain import edges).

### Owned files (10)

- `apps/web/src/browser/` `acquisition-admin-api.ts`, `acquisition-admin-state.ts`, `acquisition-admin.tsx`
- `apps/web/tests/` `browser-acquisition-admin.e2e.mjs`, `browser-acquisition-admin.test.ts`, `browser-pending-requests.e2e.mjs`, `browser-pending-requests.test.ts`
- `packages/core/src/` `stages.ts`
- `services/pipeline-rs/src/acquisition/` `import_match.rs`, `import_resolution.rs`

### Validate

Owned tests: 2.

```bash
npm run typecheck -w @mint/web
npm exec -w @mint/web -- tsx --test --test-force-exit tests/browser-acquisition-admin.test.ts tests/browser-pending-requests.test.ts
npm run typecheck -w @mint/core
cargo test --locked --manifest-path services/pipeline-rs/Cargo.toml
```

> Changing owned `packages/*` files affects every consumer: run root `npm run typecheck` (`npm run agents -- affected` does this automatically).

<!-- agents:generated:end -->
