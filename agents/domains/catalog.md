# Rust metadata catalog (`catalog`)

Treat provider scope, provenance, and partial metadata explicitly. Never guess identity or mark unavailable sources as empty successes.

Music search, artists, albums, charts, credits and lyrics come from the first plugin that offers `music`; the routes keep the old name `/v1/ytmusic/…`. `/v1/ytmusic/artists/{id}` holds only the latest ten or so of each kind of release; `/v1/ytmusic/artists/{id}/releases` reads the full lists (at most 500, newest first). Their next pages only load with the `visitorData` of the first one.

Searches page on with the opaque `next` of an answer, sent back as `page` (one source and one kind only). `/v1/ytmusic/credits/{id}` is empty when a song has none. The import check re-reads only the first page of the search it is given, so clients send a song found further down with a search of its own (`songSearch` in `packages/client/src/search.ts`).

<!-- agents:generated:start — do not edit below; run `npm run agents:sync` -->

## Generated map

- **Scope:** Catalog storage, search, MusicBrainz ingestion, and music search through plugins.
- **Read before editing:** [services/catalog-rs/README.md](../../services/catalog-rs/README.md) (UI: also check desktop and phone layouts per DESIGN.md).
- **Imports from:** none
- **Imported by:** none
- **Live detail:** `npm run agents -- map catalog` (exports, line counts, cross-domain import edges).

### Owned files (36)

- `services/cache-rs/` `.gitignore`, `Cargo.lock`, `Cargo.toml`
- `services/cache-rs/src/` `lib.rs`, `stats.rs`
- `services/catalog-rs/` `.gitignore`, `Cargo.lock`, `Cargo.toml`, `README.md`
- `services/catalog-rs/migrations/` `0000_init.sql`
- `services/catalog-rs/src/` `bootstrap.rs`, `bridge.rs`, `demand.rs`, `demand_tests.rs`, `grouping_tests.rs`, `hydrate.rs`, `hydrate_tests.rs`, `lib.rs`, `main.rs`, `mirror_snapshot.rs`, `music.rs`, `provider_isolation_tests.rs`, `real_schema_tests.rs`, `spotify.rs`, `spotify_search_tests.rs`, `tracklist_evidence.rs`, `worker.rs`, `worker_tests.rs`
- `services/catalog-rs/src/music/` `refresh.rs`, `tests.rs`
- `services/catalog-rs/src/worker/` `discography.rs`, `lookup.rs`, `search.rs`
- `services/catalog-rs/tests/` `bootstrap.rs`, `executable.rs`, `spotify.rs`

### Validate

No owned automated tests; add focused tests with behavior changes.

```bash
cargo test --locked --manifest-path services/catalog-rs/Cargo.toml
```

> Schema changes require validation against disposable PostgreSQL databases. Do not rewrite applied migrations.

<!-- agents:generated:end -->
