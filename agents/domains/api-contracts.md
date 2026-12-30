# Rust HTTP and browser contracts (`api-contracts`)

Keep cookie sessions, exact mutation origins, and approved-account access on the server. Keep database and provider credentials out of client DTOs.

`POST /api/browser-auth/password` changes the caller's own password and keeps only their current session. `POST /api/admin/accounts/{id}/reset-password` returns a temporary password once and ends all of that member's sessions; never log it. `POST /api/browser-auth/delete-account` (with the password) and `POST /api/admin/accounts/{id}/delete` (suspended or declined accounts only) remove an account: shared playlists, Blends and Jams pass to someone in them first, and the last admin can't leave. `GET /api/music/export` is the caller's likes, playlists and plays as CSV; `packages/client/src/song-list.ts` reads its columns back for an import and skips rows with `Played At`.

`users.clean_only` (`POST /api/admin/accounts/{id}/clean`) keeps songs with `tracks.explicit` from a member: `local_track::upload_access` must guard every query that shows or plays a track for someone. Adding and importing then pick the clean version or refuse. A song `explicit_songs.rs` has not looked up yet counts as clean.

Following an artist (`PUT /api/music/artist-follows/{id}`) is the request to add their music: `followed_releases.rs` checks followed artists twice a day and adds releases that came out since to each follower's library as background downloads. `everything: true` adds older releases too, until the artist is unfollowed. No browser needs to be open. Home's `new-releases` shelf reads the same stored releases and never waits for the catalog.

`/rest/*` is the Subsonic API for other music apps (`subsonic.rs`), answered only with `MINT_SUBSONIC=true`. Each app has its own password from `/api/music/other-apps` (`subsonic_apps.rs`), tied to a `sessions` row, so ending a member's sessions ends their apps. Sign-in travels in the URL: never log `/rest` queries.

`/api/auth/stem*` (`stem.rs`, [docs/stem.md](../../docs/stem.md)) signs people in through Stem, another server that speaks OpenID Connect; `/api/oauth/*` and `/oauth/*` are the opposite, where Mint is that server for others. Only `users.stem_issuer` with `stem_sub` says whose account it is, never an email. `users.password_hash` can be null since then: such a person proves who they are at Stem (`sessions.stem_proved_at`) before a change that asks for the password. `users.stem_admin` marks a role that Stem gave, the only one it takes away; the last administrator stays. Without the three `MINT_STEM_*` variables only `GET /api/auth/stem` tells of it, with `connected: false`, and the browser shows nothing.

<!-- agents:generated:start — do not edit below; run `npm run agents:sync` -->

## Generated map

- **Scope:** Rust API routes, authorization, and browser request and response contracts.
- **Read before editing:** this card.
- **Imports from:** [`collections`](collections.md), [`mix`](mix.md), [`playback`](playback.md), [`providers`](providers.md), [`wrapped`](wrapped.md)
- **Imported by:** [`acquisition`](acquisition.md), [`analysis`](analysis.md), [`collections`](collections.md), [`devices`](devices.md), [`library`](library.md), [`mix`](mix.md), [`mobile`](mobile.md), [`playback`](playback.md), [`providers`](providers.md), [`web-shell`](web-shell.md), [`workers`](workers.md), [`wrapped`](wrapped.md)
- **Live detail:** `npm run agents -- map api-contracts` (exports, line counts, cross-domain import edges).

### Owned files (230)

- `packages/client/` `package.json`, `tsconfig.json`
- `packages/client/src/` `along.ts`, `analysis.ts`, `assistant.ts`, `auth.ts`, `billing.ts`, `catalog.ts`, `choosing.ts`, `creature.ts`, `device-queue.ts`, `devices.ts`, `enhance.ts`, `feature-icons.ts`, `feature-run.ts`, `feature-ui.ts`, `features.ts`, `help.ts`, `history.ts`, `home.ts`, `index.ts`, `joining.ts`, `library.ts`, `links.ts`, `look.ts`, `markdown.ts`, `music.ts`, `people.ts`, `phone-app.ts`, `picture.ts`, `pixels.ts`, `playback.ts`, `playlist-menu.ts`, `playlists.ts`, `plugin-links.ts`, `plugins.ts`, `profiles.ts`, `qr.ts`, `releases.ts`, `reorder.ts`, `search-identity.ts`, `search.ts`, `sing.ts`, `song-list.ts`, `song-shape.ts`, `sound.ts`, `taste.ts`, `telemetry.ts`, `theme.ts`, `versions.ts`
- `packages/client/tests/` `along.test.ts`, `analysis.test.ts`, `app-page.test.ts`, `assistant.test.ts`, `billing.test.ts`, `choosing.test.ts`, `client.test.ts`, `creature.test.ts`, `device-queue.test.ts`, `feature-run.test.ts`, `features.test.ts`, `history.test.ts`, `joining.test.ts`, `library.test.ts`, `links.test.ts`, `look.test.ts`, `people.test.ts`, `phone-app.test.ts`, `picture.test.ts`, `playback.test.ts`, `playlist-menu.test.ts`, `playlists.test.ts`, `plugin-links.test.ts`, `plugins.test.ts`, `profiles.test.ts`, `qr.test.ts`, `releases.test.ts`, `reorder.test.ts`, `search-identity.test.ts`, `search.test.ts`, `sing.test.ts`, `smart-playlists.test.ts`, `song-list.test.ts`, `song-shape.test.ts`, `stations.test.ts`, `taste.test.ts`, `telemetry.test.ts`, `theme.test.ts`, `versions.test.ts`
- `packages/client/tests/fixtures/` `feature-screen.checked.json`, `feature-screen.sample.json`
- `services/api-rs/` `.gitignore`, `Cargo.lock`, `Cargo.toml`, `README.md`, `build.rs`
- `services/api-rs/src/` `account_removal.rs`, `acquisition_admin.rs`, `acquisition_admin_tests.rs`, `acquisition_requests.rs`, `analysis_admin.rs`, `analysis_admin_tests.rs`, `analysis_read.rs`, `analysis_read_tests.rs`, `app_auth.rs`, `artist_follows.rs`, `assistant_tests.rs`, `blends.rs`, `blends_tests.rs`, `browser_accounts.rs`, `browser_accounts_tests.rs`, `browser_auth.rs`, `browser_catalog_search.rs`, `browser_home.rs`, `browser_home_tests.rs`, `browser_library.rs`, `browser_music.rs`, `browser_music_tests.rs`, `browser_utilities.rs`, `cast.rs`, `catalog.rs`, `catalog_contract_tests.rs`, `catalog_pages.rs`, `catalog_pages_tests.rs`, `clean_songs.rs`, `collection_actions.rs`, `collection_store.rs`, `collections.rs`, `device_commands.rs`, `device_control_tests.rs`, `device_poll.rs`, `devices.rs`, `discovery.rs`, `discovery_routes.rs`, `followed_releases.rs`, `followed_releases_tests.rs`, `happened.rs`, `heard.rs`, `import_list.rs`, `jams.rs`, `jams_tests.rs`, `kept.rs`, `lib.rs`, `library_admin.rs`, `library_growth.rs`, `library_pins.rs`, `listenbrainz.rs`, `listenbrainz_tests.rs`, `local_track.rs`, `looks.rs`, `lyrics_provider.rs`, `lyrics_provider_tests.rs`, `lyrics_search.rs`, `lyrics_translation.rs`, `main.rs`, `music_export.rs`, `music_state.rs`, `music_state_routes.rs`, `music_videos.rs`, `oauth_tests.rs`, `pace.rs`, `people.rs`, `people_tests.rs`, `phone_app.rs`, `playback_queue.rs`, `player_items.rs`, `player_metadata.rs`, `player_metadata_lyrics_corrections_tests.rs`, `profiles.rs`, `profiles_tests.rs`, `public_artwork.rs`, `public_artwork_tests.rs`, `recommend.rs`, `saved_albums.rs`, `search_request_tests.rs`, `search_requests.rs`, `song_admin.rs`, `song_credits.rs`, `song_names.rs`, `song_requests.rs`, `song_sort.rs`, `starters.rs`, `static_web.rs`, `stem.rs`, `subsonic.rs`, `subsonic_apps.rs`, `subsonic_tests.rs`, `taste.rs`, `telemetry.rs`, `tests.rs`, `themes.rs`, `themes_tests.rs`, `weekly.rs`
- `services/api-rs/src/billing/` `admin.rs`, `connection.rs`, `legal.rs`, `mod.rs`, `public.rs`, `stripe.rs`, `tests.rs`
- `services/api-rs/src/linked/` `mod.rs`, `people.rs`, `player.rs`, `playlists.rs`, `tests.rs`, `told.rs`
- `services/api-rs/src/sources/` `ask.rs`, `better.rs`, `compare.rs`, `later.rs`, `mod.rs`, `tests.rs`, `versions.rs`, `versions_tests.rs`, `views.rs`
- `services/api-rs/src/stem/` `provider.rs`, `tests.rs`
- `services/api-rs/tests/` `browser_auth_http_contract.rs`, `browser_auth_process_contract.rs`, `browser_library_compile_contract.rs`, `browser_library_process_contract.rs`, `browser_metadata_contract.rs`, `collection_store.rs`, `discovery.rs`, `music_state.rs`, `playback_queue.rs`, `playback_queue_edit_contract.rs`, `player_items.rs`, `player_metadata.rs`, `process.rs`

### Validate

Owned tests: 39.

```bash
npm run typecheck -w @mint/client
npm exec -w @mint/client -- tsx --test tests/along.test.ts tests/analysis.test.ts tests/app-page.test.ts tests/assistant.test.ts tests/billing.test.ts tests/choosing.test.ts tests/client.test.ts tests/creature.test.ts tests/device-queue.test.ts tests/feature-run.test.ts tests/features.test.ts tests/history.test.ts tests/joining.test.ts tests/library.test.ts tests/links.test.ts tests/look.test.ts tests/people.test.ts tests/phone-app.test.ts tests/picture.test.ts tests/playback.test.ts tests/playlist-menu.test.ts tests/playlists.test.ts tests/plugin-links.test.ts tests/plugins.test.ts tests/profiles.test.ts tests/qr.test.ts tests/releases.test.ts tests/reorder.test.ts tests/search-identity.test.ts tests/search.test.ts tests/sing.test.ts tests/smart-playlists.test.ts tests/song-list.test.ts tests/song-shape.test.ts tests/stations.test.ts tests/taste.test.ts tests/telemetry.test.ts tests/theme.test.ts tests/versions.test.ts
cargo test --locked --manifest-path services/api-rs/Cargo.toml
```

> Changing owned `packages/*` files affects every consumer: run root `npm run typecheck` (`npm run agents -- affected` does this automatically).

<!-- agents:generated:end -->
