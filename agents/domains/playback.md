# Browser playback (`playback`)

Keep one player mounted across navigation, preserve queue occurrences, and restore accounts paused. Optional analysis and voice failure must not stop songs. Trouble that leaves the music playing goes to the `quiet` callback (the admin's health page), never to the listener.

A song that breaks is tried once more from its position, then skipped; three in a row stop on the first of them. Offline, the queue goes on with the next downloaded song, but a song someone picked never turns into another. The phone's `engine.ts` follows the same rules without timers, which Android holds back while locked.

On a busy server, streams, queue look-ups and playback changes wait up to three seconds for a place (`soon` in `services/api-rs/src/lib.rs`) before a 503, ahead of volunteer transfers.

Autoplay adds similar songs from `/api/music/discover?mode=radio` when fewer than two are left; the rules are shared in `packages/client/src/queue.ts`. Whatever decides the next song itself (a Jam, the DJ, a radio, smart shuffle, a list still importing) must keep it out: `autoplaySeed` in the browser, `holdAutoplay` on the phone.

The phone brings the next two songs into its cache once a song is ten seconds in (`prepare` in `engine.ts` and `client.ts`) and drops them when they have played.

Without a fade, songs join without a gap: the browser starts the preloaded deck 30 ms before the end (`join`), Android lines the next song up in the same ExoPlayer (`setMintNext`, reported back as `mintNext`), and iOS swaps to a second loaded player at the end. Anything that changes the next song must go through `cancelStandby`.

Sing mode (`sing` command, never saved) is there when a plugin brings its button (`currentVoice` in `packages/client/src/features.ts`, [docs](../../docs/feature-plugins.md#111-the-button-that-turns-the-singer-down)). It turns down the centre of the vocal range live. `apps/web/src/lib/voice-reducer.ts` runs in an AudioWorklet, which needs HTTPS or localhost; `apps/mobile/plugins/dsp/MintVoice.java` and `plugins/dsp/MintDsp.m` are the same algorithm for Android and iOS, so change all three together.

The sleep timer (`packages/client/src/sleep.ts`, shared by both players) is never saved. After it stops the music the player state says `slept`: the DJ and a Jam may not start it again, only the listener. "End of this song" must keep every early start of the next song away (`transition`, `join`, `cancelStandby`).

The player's colours by song part, the Chorus button ("Best bit" when no chorus is certain) and the beat the cover moves to come from the stored analysis through `packages/client/src/song-shape.ts`, for both apps. Anything missing or uncertain is left out, and the beat rests for reduced motion and while another device or speaker plays.

On Android the phone remembers the equalizer and effects (`tone`) for each pair of headphones, speaker or car by name (`sounds` in `engine.ts`, output from `mintOutput` in `MintRemote.kt`); one without its own sound uses the phone's. Browsers can't name the headphones, so the web keeps one sound per browser.

Queues are put in order by neighbour (`move` with `before`, and `after: true` to land below it), so a move stays right while other songs come and go. `clear` keeps the removed songs for an hour under the id in `cleared`; `restore` with that id puts them back behind the current song (Undo).

Both players hold the one queue that was replaced (in memory, not saved) and go back to it with `back` on the web and `goBack` on the phone. A queue heard for under `BRIEF_QUEUE_MS` never takes its place, and songs of a Jam or another device (`shared`, `borrowed` on the phone) are never kept.

Whoever hosts the music (the DJ) is a plugin, `player.host` ([docs](../../docs/feature-plugins.md#13-somebody-who-hosts-the-music)). `packages/client/src/host.ts` is the runner for both players: it takes sets and lines, queues them in time and tells how songs went down. Only the player's reports drive it, never a timer, because phones hold those back behind the lock screen. It must not learn anything about taste or scripts. The browser's side is `components/app/host` with `lib/host`, the phone's `features/host`.

Mix it is a kind of shuffle: turning shuffle off brings the old order back, and no playlist is ever rewritten. Queues on the server take `mix` as a shuffle mode; queues in the app ask `POST /api/player/djx/order` through `mixOrder` in `packages/client/src/queue.ts`. Both order at most 500 songs, with ones that were never measured last.

<!-- agents:generated:start — do not edit below; run `npm run agents:sync` -->

## Generated map

- **Scope:** Browser transport, queues, audio delivery, DSP, DJ timing, and lyrics.
- **Read before editing:** [agents/browser-testing-and-mocks.md](../browser-testing-and-mocks.md) (UI: also check desktop and phone layouts per DESIGN.md).
- **Imports from:** [`acquisition`](acquisition.md), [`analysis`](analysis.md), [`api-contracts`](api-contracts.md), [`collections`](collections.md), [`devices`](devices.md), [`library`](library.md), [`mix`](mix.md), [`providers`](providers.md), [`realtime`](realtime.md), [`web-shell`](web-shell.md)
- **Imported by:** [`acquisition`](acquisition.md), [`analysis`](analysis.md), [`api-contracts`](api-contracts.md), [`collections`](collections.md), [`devices`](devices.md), [`library`](library.md), [`mix`](mix.md), [`mobile`](mobile.md), [`providers`](providers.md), [`web-shell`](web-shell.md), [`wrapped`](wrapped.md)
- **Live detail:** `npm run agents -- map playback` (exports, line counts, cross-domain import edges).

### Owned files (65)

- `apps/web/public/icons/` `mint.svg`
- `apps/web/public/landing/` `app-now-playing.webp`, `credits.json`, `web-home.webp`, `web-search.webp`
- `apps/web/public/looks/` `blocks.png`, `item-admin.png`, `item-home.png`, `item-library.png`, `item-mix.png`, `item-search.png`, `item-settings.png`
- `apps/web/src/browser/` `history-api.ts`, `history-state.ts`, `history.tsx`, `legacy-service-worker.ts`, `retire-sw.js`
- `apps/web/src/components/app/` `host/host-provider.tsx`, `host/host-ui.tsx`, `now-playing-cards.tsx`, `now-playing.tsx`, `player-controls.tsx`, `player-devices.tsx`, `player-panels.tsx`, `player-sheet-gesture.ts`, `player.tsx`, `sleep-timer.tsx`
- `apps/web/src/lib/` `browser-dsp.ts`, `listening-history.ts`, `lyrics.ts`, `native-player.ts`, `playback-sync.ts`, `player-analysis.ts`, `player-protocol.ts`, `progressive-queue.ts`, `shuffle-mode.ts`, `smart-fades.ts`, `voice-reducer.ts`, `voice-worklet.ts`
- `apps/web/src/lib/host/` `store.ts`, `voice-frame.ts`, `voice.ts`
- `apps/web/tests/` `browser-history.e2e.mjs`, `browser-history.test.ts`, `host.test.ts`, `native-player.test.ts`, `playback-sync.test.ts`, `player-sheet.test.ts`, `voice-reducer.test.ts`
- `packages/client/src/` `host.ts`, `latin.ts`, `lyric-card.ts`, `lyrics.ts`, `queue.ts`, `sleep.ts`, `voice-kit.ts`
- `packages/client/tests/` `host.test.ts`, `latin.test.ts`, `lyric-card.test.ts`, `lyrics.test.ts`, `queue.test.ts`, `sleep.test.ts`
- `services/api-rs/src/plugins/feature/` `fetching.rs`, `hosting.rs`, `hosting_tests.rs`

### Validate

Owned tests: 12.

```bash
npm run typecheck -w @mint/web
npm exec -w @mint/web -- tsx --test --test-force-exit tests/browser-history.test.ts tests/host.test.ts tests/native-player.test.ts tests/playback-sync.test.ts tests/player-sheet.test.ts tests/voice-reducer.test.ts
npm run typecheck -w @mint/client
npm exec -w @mint/client -- tsx --test tests/host.test.ts tests/latin.test.ts tests/lyric-card.test.ts tests/lyrics.test.ts tests/queue.test.ts tests/sleep.test.ts
```

> Changing owned `packages/*` files affects every consumer: run root `npm run typecheck` (`npm run agents -- affected` does this automatically).

<!-- agents:generated:end -->
