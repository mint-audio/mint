# Providers and imports (`providers`)

Credentials remain server-side. Separate unavailable providers, empty results, and ambiguous recording matches.

A listening history (`history` in `POST /api/spotify-import/list`) is an import source of kind `plays`: items hold their plays until a song matches, then `add_plays` moves them to `music_history` under IDs that make a second import harmless.

<!-- agents:generated:start — do not edit below; run `npm run agents:sync` -->

## Generated map

- **Scope:** Spotify imports, external metadata, and chart browse.
- **Read before editing:** [docs/imports.md](../../docs/imports.md), [docs/stations.md](../../docs/stations.md) (UI: also check desktop and phone layouts per DESIGN.md).
- **Imports from:** [`api-contracts`](api-contracts.md), [`collections`](collections.md), [`library`](library.md), [`playback`](playback.md), [`realtime`](realtime.md), [`web-shell`](web-shell.md)
- **Imported by:** [`api-contracts`](api-contracts.md), [`collections`](collections.md), [`library`](library.md), [`mobile`](mobile.md), [`playback`](playback.md), [`web-shell`](web-shell.md)
- **Live detail:** `npm run agents -- map providers` (exports, line counts, cross-domain import edges).

### Owned files (45)

- `apps/web/src/browser/` `import-store.test.ts`, `import-store.ts`, `imports.tsx`, `plugins-admin.tsx`
- `apps/web/src/components/app/` `import-credentials-panel.tsx`, `spotify-import-panel.tsx`
- `apps/web/src/lib/` `charts.ts`, `spotify-import-client.ts`, `spotify-import-model.ts`
- `docs/` `imports.md`, `plugins.md`, `writing-plugins.md`
- `examples/plugins/free-music/` `server.mjs`
- `packages/client/src/` `spotify-import.ts`
- `services/api-rs/src/` `spotify_admin.rs`, `spotify_admin_tests.rs`, `spotify_import.rs`, `spotify_import_upload.rs`
- `services/api-rs/src/plugins/` `links.rs`, `links_tests.rs`, `mixed.rs`, `mod.rs`, `search.rs`, `songs.rs`, `supply.rs`, `tests.rs`, `web.rs`
- `services/api-rs/src/plugins/feature/` `ask.rs`, `calls.rs`, `events.rs`, `give.rs`, `host.rs`, `mod.rs`, `news.rs`, `notices.rs`, `own_tests.rs`, `packs.rs`, `screen.rs`, `settings.rs`, `tests.rs`, `ticks.rs`, `voice.rs`
- `services/pipeline-rs/src/` `spotify_album.rs`, `spotify_import.rs`, `spotify_import_items.rs`

### Validate

Owned tests: 1.

```bash
npm run typecheck -w @mint/web
npm exec -w @mint/web -- tsx --test --test-force-exit src/browser/import-store.test.ts
npm run typecheck -w @mint/client
```

> Changing owned `packages/*` files affects every consumer: run root `npm run typecheck` (`npm run agents -- affected` does this automatically).

<!-- agents:generated:end -->
