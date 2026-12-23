# Application runtime and schema (`platform`)

Keep app and catalog databases separate. Apply schema changes transactionally and verify the baseline with disposable PostgreSQL.

<!-- agents:generated:start — do not edit below; run `npm run agents:sync` -->

## Generated map

- **Scope:** Mint server composition, fresh database bootstrap, and application statistics.
- **Read before editing:** this card.
- **Imports from:** none
- **Imported by:** [`library`](library.md)
- **Live detail:** `npm run agents -- map platform` (exports, line counts, cross-domain import edges).

### Owned files (85)

- `./` `package.json`, `tsconfig.base.json`
- `apps/web/` `package.json`, `tsconfig.json`
- `packages/core/` `package.json`, `tsconfig.json`
- `packages/core/test-fixtures/catalog/` `catalog-client.test.ts`, `catalog-client.ts`, `catalog-search-terms.test.ts`, `catalog-search-terms.ts`
- `services/bootstrap-rs/` `.gitignore`, `Cargo.lock`, `Cargo.toml`, `README.md`
- `services/bootstrap-rs/migrations/` `0000_init.sql`, `0001_stations.sql`, `0002_telemetry.sql`, `0003_station_lineups.sql`, `0004_audio_quality.sql`, `0005_music_videos.sql`, `0006_jam_audio_device.sql`, `0007_youtube_import.sql`, `0008_issue_report_notes.sql`, `0011_acquisition_queue.sql`, `0012_listenbrainz.sql`, `0013_list_import.sql`, `0014_subsonic_apps.sql`, `0015_library_pins.sql`, `0016_followed_releases.sql`, `0017_song_versions.sql`, `0018_artist_exclusions.sql`, `0019_artist_picks.sql`, `0020_jam_visitors.sql`, `0021_playlist_sharing.sql`, `0022_invites.sql`, `0023_play_import.sql`, `0024_weekly_mixes.sql`, `0025_playlist_entry_times.sql`, `0026_explicit_songs.sql`, `0027_clean_songs.sql`, `0028_track_lyrics.sql`, `0029_station_shelf.sql`, `0030_member_invites.sql`, `0031_profiles.sql`, `0032_cache_days.sql`, `0034_mix_source.sql`, `0035_mix_heard.sql`, `0036_health_critical.sql`, `0037_themes.sql`, `0038_oauth.sql`, `0039_assistant.sql`, `0040_billing.sql`, `0041_plugins.sql`, `0042_song_origins.sql`, `0043_choosing_sources.sql`, `0044_plugin_links.sql`, `0045_fewer_stations.sql`, `0046_best_copies.sql`, `0047_versions.sql`, `0048_plugin_features.sql`, `0049_covers.sql`, `0050_import_services.sql`, `0051_profiles_and_follows.sql`, `0052_public_by_default.sql`, `0053_stem.sql`
- `services/bootstrap-rs/migrations/upgrades/` `0000_init_from_412f75bb.sql`
- `services/bootstrap-rs/src/` `lib.rs`, `migrations.rs`
- `services/bootstrap-rs/tests/` `original_baseline.rs`, `password_file.rs`, `postgres.rs`
- `services/mintd-rs/` `.gitignore`, `Cargo.lock`, `Cargo.toml`, `README.md`
- `services/mintd-rs/src/` `acquisition.rs`, `analysis.rs`, `lib.rs`, `main.rs`, `plugins.rs`, `spotify_import.rs`, `spotify_supervisor_tests.rs`
- `services/mintd-rs/tests/` `acquisition.rs`, `catalog_priority.rs`, `process.rs`

### Validate

Owned tests: 2.

```bash
npm run typecheck -w @mint/web
npm run typecheck -w @mint/core
npm exec -w @mint/core -- tsx --test test-fixtures/catalog/catalog-client.test.ts test-fixtures/catalog/catalog-search-terms.test.ts
cargo test --locked --manifest-path services/bootstrap-rs/Cargo.toml
cargo test --locked --manifest-path services/mintd-rs/Cargo.toml
```

> Changing owned `packages/*` files affects every consumer: run root `npm run typecheck` (`npm run agents -- affected` does this automatically).
> Schema changes require validation against disposable PostgreSQL databases. Do not rewrite applied migrations.

<!-- agents:generated:end -->
