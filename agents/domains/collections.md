# Collections (`collections`)

Keep edits account-scoped and preserve occurrence order, including duplicates. A shelf read must never trigger acquisition. Both apps order Your Library with `packages/client/src/library.ts`; Recents means last saved or changed, not last played. The collections list, detail and Home send `artworkUrls` (four different albums) for playlists without their own `artworkUrl`; draw them with `coverUrls`. It also sends `pins` for saved albums, followed artists, stations and Blends, set with `PUT`/`DELETE /api/music/pins/{kind}/{id}`; a pin is a flag on the row that puts the item in the library, so it goes with it. Playlists keep pin and folder in `/organization`. The dots on a library item act on that item, with the same actions in both apps. People on a playlist are owner, editor or viewer (`music_members.can_edit`); every write checks it in `collection_store.rs`. The owner's `share` action (`access`: off, listen, edit) keeps one link per fixed playlist, opened with `GET`/`POST /api/music/shared-playlists/{code}`; `role` changes one person. `packages/client/src/playlists.ts` holds the labels, link parsing and "Save as playlist"; the browser saves a server-kept queue with `sourceQueueId`.

A playlist song moves with `{action:"move", entryId, before|after: <entryId>}`. Likes and playlist pages take `sort=recent|title|artist|album`; without it a playlist has its own order. Sorting is a view: it never rewrites positions, so reordering is off while a playlist is sorted. Both apps share the drop logic in `packages/client/src/reorder.ts`. Both add songs with `appendSongs` in `packages/client/src/library.ts`, which splits long lists (1,000 ids a request) and leaves out repeats.

Home's `mixes` (`daily`, `rediscover`, `last-year`) are modes of `GET /api/music/discover`; `pace` is `GET /api/music/pace?period=walk|jog|run` (`pace.rs`); the server lists only those with enough songs, and `MIXES` in `packages/client/src/home.ts` names and draws them on web and phone, with the `choices` of a mix as chips on its page. What counts as a play rather than a skip is defined once, in `services/api-rs/src/taste.rs`.

A new listener picks artists at `/api/music/starters` (`starters.rs`). Until there are plays, Home's catalog shelves and the DJ's new songs start from those picks. Picking is not following: following makes the browser import an artist's whole catalog.

Both history pages group and fold plays with `packages/client/src/history.ts`; removing a folded row removes every play in it, one `DELETE` each.

That history summed per song is the question `taste` of a plugin that may see the library, such as the DJ. `GET /api/music/taste` says the same to apps from when the DJ was a part of Mint.

Anything Mint chooses for a listener must leave out what they blocked (`music_exclusions` by song, `music_artist_exclusions` by artist): `taste::allowed` in SQL, `blocked` from `@mint/client/taste` in the apps. What they open themselves always plays in full. `PUT /api/music/collections/{id}/exclusions` blocks the songs a playlist has at that moment; songs added later are not.

Stations in the list carry `forYou`, the listener's order (opened lately, then artists they play); `homeStations` in `packages/client/src/stations.ts` uses it for Home only. Other pages keep the administrator's order.

<!-- agents:generated:start — do not edit below; run `npm run agents:sync` -->

## Generated map

- **Scope:** Likes, playlists, shared collections, and discovery shelves.
- **Read before editing:** this card (UI: also check desktop and phone layouts per DESIGN.md).
- **Imports from:** [`acquisition`](acquisition.md), [`analysis`](analysis.md), [`api-contracts`](api-contracts.md), [`library`](library.md), [`mix`](mix.md), [`playback`](playback.md), [`providers`](providers.md), [`realtime`](realtime.md), [`web-shell`](web-shell.md)
- **Imported by:** [`acquisition`](acquisition.md), [`analysis`](analysis.md), [`api-contracts`](api-contracts.md), [`library`](library.md), [`mix`](mix.md), [`mobile`](mobile.md), [`playback`](playback.md), [`providers`](providers.md), [`web-shell`](web-shell.md), [`workers`](workers.md), [`wrapped`](wrapped.md)
- **Live detail:** `npm run agents -- map collections` (exports, line counts, cross-domain import edges).

### Owned files (44)

- `apps/web/src/browser/` `collections.tsx`, `playlist-actions.tsx`, `playlist-detail.tsx`, `playlist-join.tsx`, `playlist-mix.test.ts`, `playlist-mix.tsx`, `radio-host.tsx`, `radio.test.ts`, `radio.ts`, `search-landing.tsx`, `smart-playlist.tsx`, `smart-shuffle-host.tsx`, `song-track-list.tsx`, `stations-api.ts`, `stations.tsx`
- `apps/web/src/browser/stations-admin/` `ai-panel.tsx`, `builder.tsx`, `cover-designer.tsx`, `index.tsx`, `shared.tsx`
- `apps/web/src/components/app/` `collection-actions.tsx`, `discovery-shelves.tsx`, `like-button.tsx`, `likes-store.ts`, `mint-cover.tsx`, `music-item.tsx`, `music-track-list.tsx`, `music-video.tsx`, `playlist-picker.tsx`, `playlists.ts`, `save-album-button.tsx`, `shelf.tsx`, `track-music-actions.tsx`
- `apps/web/src/lib/` `music-client.ts`, `music-gestures.ts`
- `apps/web/tests/` `music-gestures.test.ts`, `static-collections.e2e.mjs`
- `docs/` `stations.md`
- `packages/client/src/` `smart-playlists.ts`, `stations.ts`
- `packages/core/src/` `music.ts`
- `services/api-rs/src/` `explicit_songs.rs`, `station_spec.rs`, `stations.rs`

### Validate

Owned tests: 3.

```bash
npm run typecheck -w @mint/web
npm exec -w @mint/web -- tsx --test --test-force-exit src/browser/playlist-mix.test.ts src/browser/radio.test.ts tests/music-gestures.test.ts
npm run typecheck -w @mint/client
npm run typecheck -w @mint/core
```

> Changing owned `packages/*` files affects every consumer: run root `npm run typecheck` (`npm run agents -- affected` does this automatically).

<!-- agents:generated:end -->
