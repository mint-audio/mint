# Library and indexing (`library`)

Keep originals read-only, lookup bounded, and file access confined. Never treat missing provider metadata as a failed local file.

What both apps share about search (filters, recent picks, lyric lines, credits) is in `packages/client/src/search.ts`. `GET /api/player/lyrics/search` reads `track_lyrics`, which fills as lyrics are shown and by a slow background pass (`services/api-rs/src/lyrics_search.rs`), so a new library finds lines only after a while.

<!-- agents:generated:start — do not edit below; run `npm run agents:sync` -->

## Generated map

- **Scope:** Read-only media indexing, library browsing, and artwork.
- **Read before editing:** this card (UI: also check desktop and phone layouts per DESIGN.md).
- **Imports from:** [`api-contracts`](api-contracts.md), [`collections`](collections.md), [`platform`](platform.md), [`playback`](playback.md), [`providers`](providers.md), [`realtime`](realtime.md), [`web-shell`](web-shell.md), [`wrapped`](wrapped.md)
- **Imported by:** [`analysis`](analysis.md), [`collections`](collections.md), [`mix`](mix.md), [`mobile`](mobile.md), [`playback`](playback.md), [`providers`](providers.md), [`web-shell`](web-shell.md)
- **Live detail:** `npm run agents -- map library` (exports, line counts, cross-domain import edges).

### Owned files (88)

- `apps/web/src/browser/` `artist-follows.test.ts`, `artist-follows.ts`, `artist-page.test.tsx`, `artist-page.tsx`, `catalog-api.test.ts`, `catalog-api.ts`, `catalog-artist-menu.ts`, `catalog-pages.tsx`, `library-home.tsx`, `search-recents.ts`
- `apps/web/src/components/` `artwork.tsx`
- `apps/web/src/components/app/` `catalog-artist-albums.tsx`, `catalog-collection-songs.tsx`, `global-search.tsx`, `music-browser.tsx`, `music-links.tsx`
- `apps/web/src/lib/` `browser-catalog.ts`, `go-back.ts`, `unified-search.ts`
- `apps/web/tests/` `browser-artist.e2e.mjs`, `go-back.test.ts`, `music-links.test.ts`, `unified-search.test.ts`
- `packages/core/src/` `artwork.ts`
- `services/media-rs/` `.gitignore`, `Cargo.lock`, `Cargo.toml`, `README.md`, `build.rs`
- `services/media-rs/proto/` `media.proto`
- `services/media-rs/src/` `analysis.rs`, `files.rs`, `lib.rs`, `main.rs`, `metadata.rs`, `transcode.rs`
- `services/media-rs/tests/` `analysis_grpc.rs`
- `services/media-rs/tests/fixtures/` `fixture-alac.m4a`, `fixture.aac`, `fixture.aiff`, `fixture.flac`, `fixture.m4a`, `fixture.mp3`, `fixture.ogg`, `fixture.opus`, `fixture.wav`
- `services/pipeline-rs/` `.gitignore`, `Cargo.lock`, `Cargo.toml`, `README.md`, `build.rs`
- `services/pipeline-rs/scripts/` `generate-search-unassigned.mjs`, `generate-search-unicode.mjs`
- `services/pipeline-rs/src/` `analysis_media.rs`, `analysis_worker.rs`, `catalog_priority.rs`, `db.rs`, `files.rs`, `lib.rs`, `main.rs`, `model.rs`, `playback_cleanup.rs`, `search_request.rs`, `search_unicode_data.rs`, `status.rs`, `storage.rs`, `video_credit.rs`
- `services/pipeline-rs/src/acquisition/` `choose.rs`, `covers.rs`, `db.rs`, `download.rs`, `links.rs`, `media.rs`, `mod.rs`, `offers.rs`, `provider.rs`, `source.rs`, `suppliers.rs`, `tidy.rs`, `upgrade.rs`, `videos.rs`
- `services/pipeline-rs/tests/` `acquisition.rs`, `analysis_media.rs`, `analysis_worker.rs`, `end_to_end.rs`, `search_request_node_reference.mjs`
- `services/pipeline-rs/tests/support/` `download_contract.rs`, `download_fixture.rs`

### Validate

Owned tests: 6.

```bash
npm run typecheck -w @mint/web
npm exec -w @mint/web -- tsx --test --test-force-exit src/browser/artist-follows.test.ts src/browser/artist-page.test.tsx src/browser/catalog-api.test.ts tests/go-back.test.ts tests/music-links.test.ts tests/unified-search.test.ts
npm run typecheck -w @mint/core
cargo test --locked --manifest-path services/media-rs/Cargo.toml
```

> Changing owned `packages/*` files affects every consumer: run root `npm run typecheck` (`npm run agents -- affected` does this automatically).

<!-- agents:generated:end -->
