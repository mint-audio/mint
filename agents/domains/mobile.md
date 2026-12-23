# Expo listener (`mobile`)

> iOS and Android listening, mobile navigation, authenticated playback and offline storage.

The phone's Reduce Motion setting is read with `src/hooks/useReduceMotion.ts`; Reanimated follows it by itself, so only `Animated` and scrolling need the hook.

## Boundaries

- Own the Expo iOS and Android listener, not the browser admin portal. Reuse Rust member endpoints and never acquire recordings as a side effect of browsing.

## Invariants

- Keep sessions in SecureStore. Scope SQLite records and downloaded audio to one person on one server. A session that ends by itself (HTTP 401) drops only the token; purge on sign-out or when someone else signs in. Reject cross-origin API calls and never turn an HTTP refusal into a cached success.
- What can be asked for again (answers, songs that played lately) goes through `src/services/answers.ts` and `songsFolder`, which have limits, and never fails a page. What can't be lost stays in the `records` of `client.ts`. Give an answer a place in `KEPT` to show it offline, and in `needed` if downloads depend on it.

## Entry points and gotchas

- Start at `apps/mobile/App.tsx`, then `src/navigation/RootNavigator.tsx`, `src/screens/index.tsx` (route → screen), `src/services/client.ts` and `src/features/player/`. Shared UI lives in a few files under `src/ui/` (theme, primitives, rows, cards, headers, player, sheets); pages live in `src/screens/`; domain logic and data in `src/features/<area>/`. Install dependencies inside `apps/mobile`; the root workspace does not build the phone app.
- Android pauses JavaScript timers behind the lock screen. Anything that must continue there (device sync, Jams) is driven by the player's reports or finished requests, never by a timer alone.
- The app and the Android Auto screen (`plugins/car`, `src/features/car`) share one account and one player: use `share()` and `holdPlayer()`, not `connect()` or a second engine. The car runs with no screen mounted, so nothing it needs may depend on a component.
- The launcher builds and offers the Android app (`services/mint-launcher/src/apps.rs`): it runs `build-apk.sh --out DIR` with `MINT_APP_VERSION`, `MINT_APP_BUILD` and `MINT_APP_RELEASE`. Nothing opens the app before members get it, so test before you push. The script also works by hand.
- Shared links are made and read in `packages/client/src/links.ts`, for both apps. `mint://<server>/app/…` opens the same page in the phone app (`src/navigation/links.tsx`); one for another server is refused. The browser offers it as "Open in Mint" on Android (`apps/web/src/browser/open-in-app.tsx`).

<!-- agents:generated:start — do not edit below; run `npm run agents:sync` -->

## Generated map

- **Scope:** iOS and Android listening, mobile navigation, authenticated playback and offline storage.
- **Read before editing:** [DESIGN.md](../../DESIGN.md).
- **Imports from:** [`api-contracts`](api-contracts.md), [`collections`](collections.md), [`devices`](devices.md), [`library`](library.md), [`mix`](mix.md), [`playback`](playback.md), [`providers`](providers.md), [`realtime`](realtime.md), [`web-shell`](web-shell.md), [`wrapped`](wrapped.md)
- **Imported by:** [`mix`](mix.md), [`wrapped`](wrapped.md)
- **Live detail:** `npm run agents -- map mobile` (exports, line counts, cross-domain import edges).

### Owned files (266)

- `apps/mobile/` `.gitignore`, `App.tsx`, `README.md`, `app.json`, `build-apk.sh`, `eas.json`, `icon.png`, `metro.config.js`, `package.json`, `tsconfig.json`
- `apps/mobile/assets/` `icon-background.png`, `icon-leaf.png`, `icon-themed.png`
- `apps/mobile/assets/fonts/` `LICENSE-Monocraft.txt`, `Monocraft-400.ttf`, `Monocraft-700.ttf`
- `apps/mobile/plugins/` `expoAudio.js`, `withMintCar.js`, `withMintCast.js`, `withMintCrash.js`, `withMintDsp.js`, `withMintRemote.js`, `withMintWidget.js`
- `apps/mobile/plugins/car/` `MintCar.kt`, `MintCarArt.kt`, `MintCarLists.kt`, `MintCarPlayer.kt`, `MintCarService.kt`, `MintDevice.kt`, `MintDeviceService.kt`, `MintPlayButton.kt`, `mint_car.xml`
- `apps/mobile/plugins/cast/` `MintCast.kt`
- `apps/mobile/plugins/crash/` `MintCrash.kt`
- `apps/mobile/plugins/dsp/` `MintDsp.h`, `MintDsp.java`, `MintDsp.m`, `MintDspProcessor.java`, `MintTap.h`, `MintTap.m`, `MintVoice.java`
- `apps/mobile/plugins/remote/` `MediaController.swift`, `MintRemote.kt`
- `apps/mobile/plugins/widget/` `MintWidget.kt`
- `apps/mobile/plugins/widget/res/` `drawable/mint_widget_shape.xml`, `layout/mint_widget.xml`, `xml/mint_widget.xml`
- `apps/mobile/scripts/` `check-bundle.cjs`, `icons.mjs`, `preview.gradle`, `visual-features.mjs`, `visual-rust.sh`, `visual-server.mjs`, `visual.mjs`, `web-preview.mjs`, `web-shots.mjs`
- `apps/mobile/scripts/preview/` `AndroidManifest.xml`
- `apps/mobile/scripts/preview/res/` `xml/mint_preview_network.xml`
- `apps/mobile/scripts/web/` `files-legacy.ts`, `files.ts`, `haptics.ts`, `secure-store.ts`, `sharing.ts`, `sqlite.ts`, `webview.tsx`
- `apps/mobile/src/` `types.ts`
- `apps/mobile/src/desktop/` `bridge.ts`, `frame.tsx`, `sound.ts`, `sound.web.ts`, `useDesktop.ts`
- `apps/mobile/src/features/` `sources.ts`
- `apps/mobile/src/features/car/` `host.ts`, `library.ts`
- `apps/mobile/src/features/catalog/` `describedArtist.ts`, `imports.tsx`, `radio.ts`
- `apps/mobile/src/features/devices/` `DevicesSheet.tsx`, `along.ts`, `cast.ts`, `lockScreen.ts`, `name.ts`, `playback.ts`, `realtime.ts`
- `apps/mobile/src/features/discover/` `SongList.tsx`, `Starters.tsx`, `data.ts`, `tiles.ts`, `useSlideSong.ts`
- `apps/mobile/src/features/help/` `assistant.tsx`
- `apps/mobile/src/features/host/` `HostCard.tsx`, `HostOrb.tsx`, `session.ts`
- `apps/mobile/src/features/library/` `DownloadButton.tsx`, `ItemMenu.tsx`, `PlaylistMenu.tsx`, `controls.tsx`, `data.ts`, `downloads.ts`, `enhance.tsx`, `extras.ts`, `hooks.tsx`, `styles.ts`
- `apps/mobile/src/features/plan/` `PlanCards.tsx`, `PlanHost.tsx`, `state.ts`
- `apps/mobile/src/features/player/` `LyricCard.tsx`, `MusicVideo.tsx`, `SingWait.tsx`, `SleepSheet.tsx`, `SongShape.tsx`, `SoundSheet.tsx`, `engine.ts`, `panels.tsx`, `remote.ts`, `usePlayer.ts`
- `apps/mobile/src/features/plugins/` `actions.tsx`, `artist.tsx`, `bell.tsx`, `blocks.tsx`, `companion.tsx`, `form.tsx`, `home.tsx`, `icons.tsx`, `load.ts`, `page.tsx`, `panel.tsx`, `picture.tsx`, `places.tsx`, `settings.tsx`, `songs.tsx`, `styles.ts`, `surface.tsx`
- `apps/mobile/src/features/settings/` `LookSheet.tsx`, `ThemeSheet.tsx`, `styles.ts`, `sync.ts`, `theme.ts`, `ui.tsx`, `update.tsx`
- `apps/mobile/src/features/social/` `Blends.tsx`, `JamReactions.tsx`, `JamSheet.tsx`, `actions.ts`, `avatar.tsx`, `controls.tsx`, `follow.ts`, `jam.tsx`, `people.tsx`, `profile.tsx`
- `apps/mobile/src/features/stations/` `store.ts`
- `apps/mobile/src/hooks/` `useLook.tsx`, `useQuiet.ts`, `useReduceMotion.ts`, `useRequest.ts`, `useRoom.ts`
- `apps/mobile/src/navigation/` `RootNavigator.tsx`, `Wide.tsx`, `linkRoute.ts`, `links.tsx`, `live.ts`
- `apps/mobile/src/screens/` `AlbumScreen.tsx`, `ArtistScreen.tsx`, `BlendScreen.tsx`, `CollectionScreen.tsx`, `DevicesScreen.tsx`, `DownloadsScreen.tsx`, `FeatureScreen.tsx`, `HelpScreen.tsx`, `HomeScreen.tsx`, `ImportsScreen.tsx`, `LibraryScreen.tsx`, `LinkScreen.tsx`, `MixScreen.tsx`, `NowPlayingScreen.tsx`, `PlanScreen.tsx`, `PlaylistsScreen.tsx`, `ProfileScreen.tsx`, `ReleaseScreen.tsx`, `ReportScreen.tsx`, `SavedAlbumsScreen.tsx`, `SearchScreen.tsx`, `SettingsScreen.tsx`, `SocialScreen.tsx`, `SourcesScreen.tsx`, `StationScreen.tsx`, `WelcomeScreen.tsx`, `index.tsx`
- `apps/mobile/src/services/` `answerStore.ts`, `answerStore.web.ts`, `answers.ts`, `catalog.ts`, `client.ts`, `health.tsx`, `network.ts`, `polyfills.ts`, `transport.ts`
- `apps/mobile/src/ui/` `backdrop.tsx`, `cards.tsx`, `cover.tsx`, `headers.tsx`, `icons.tsx`, `letters.tsx`, `likeButton.tsx`, `looks.tsx`, `origin.tsx`, `pageHeader.tsx`, `player.tsx`, `playerSheet.tsx`, `primitives.tsx`, `reorder.tsx`, `richText.tsx`, `rows.tsx`, `share.ts`, `sheets.tsx`, `swipe.tsx`, `switch.tsx`, `text.tsx`, `theme.ts`, `trackActions.tsx`, `versions.tsx`, `wash.tsx`
- `apps/mobile/tests/` `Car.test.mjs`, `Discover.test.mjs`, `Downloads.test.mjs`, `Extras.test.mjs`, `Jam.test.mjs`, `Library.test.mjs`, `MintDspTest.c`, `MintDspTest.java`, `Player.test.mjs`, `along.test.tsx`, `answers.test.mjs`, `assistant.test.tsx`, `car.test.tsx`, `cast.test.tsx`, `choosing.test.tsx`, `describedArtist.test.tsx`, `deviceQueue.test.tsx`, `devices.test.tsx`, `features.test.tsx`, `history.test.tsx`, `host.test.tsx`, `imports.test.tsx`, `jam.test.tsx`, `jest.setup.js`, `links.test.tsx`, `listener.test.tsx`, `lockScreen.test.tsx`, `mixes.test.tsx`, `picture.js`, `plan.test.tsx`, `plugins.test.mjs`, `profile.test.tsx`, `quiet.test.tsx`, `session.test.tsx`, `slideSong.test.tsx`, `sound.test.tsx`, `sources.test.tsx`, `starters.test.tsx`, `theme.test.tsx`, `transport.test.mjs`, `update.test.tsx`, `versions.test.tsx`, `worklets.test.mjs`, `wrapped.test.tsx`

### Validate

Owned tests: 40.

```bash
node --test apps/mobile/tests/Car.test.mjs apps/mobile/tests/Discover.test.mjs apps/mobile/tests/Downloads.test.mjs apps/mobile/tests/Extras.test.mjs apps/mobile/tests/Jam.test.mjs apps/mobile/tests/Library.test.mjs apps/mobile/tests/Player.test.mjs apps/mobile/tests/along.test.tsx apps/mobile/tests/answers.test.mjs apps/mobile/tests/assistant.test.tsx apps/mobile/tests/car.test.tsx apps/mobile/tests/cast.test.tsx apps/mobile/tests/choosing.test.tsx apps/mobile/tests/describedArtist.test.tsx apps/mobile/tests/deviceQueue.test.tsx apps/mobile/tests/devices.test.tsx apps/mobile/tests/features.test.tsx apps/mobile/tests/history.test.tsx apps/mobile/tests/host.test.tsx apps/mobile/tests/imports.test.tsx apps/mobile/tests/jam.test.tsx apps/mobile/tests/links.test.tsx apps/mobile/tests/listener.test.tsx apps/mobile/tests/lockScreen.test.tsx apps/mobile/tests/mixes.test.tsx apps/mobile/tests/plan.test.tsx apps/mobile/tests/plugins.test.mjs apps/mobile/tests/profile.test.tsx apps/mobile/tests/quiet.test.tsx apps/mobile/tests/session.test.tsx apps/mobile/tests/slideSong.test.tsx apps/mobile/tests/sound.test.tsx apps/mobile/tests/sources.test.tsx apps/mobile/tests/starters.test.tsx apps/mobile/tests/theme.test.tsx apps/mobile/tests/transport.test.mjs apps/mobile/tests/update.test.tsx apps/mobile/tests/versions.test.tsx apps/mobile/tests/worklets.test.mjs apps/mobile/tests/wrapped.test.tsx
npm --prefix apps/mobile run typecheck
npm --prefix apps/mobile test
```

<!-- agents:generated:end -->
