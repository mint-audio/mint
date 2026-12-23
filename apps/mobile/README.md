# Mint for iOS and Android

This is a React Native listener built with Expo SDK 55. Its screens are its own, except Mix, which opens the browser page in a WebView. It is not a server installer. Use the Mint launcher for the server. The browser remains the admin console.

## Development

Use Node 22.18+ and run these inside `apps/mobile` in a full Mint checkout, not at the repository root. This project has its own lockfile so native React and Metro do not replace the browser's dependencies. Metro reads the shared logic from `packages/client`; TypeScript resolves contracts from `packages`.

```sh
npm ci
npm run typecheck
npm test
npx expo export --platform all
npm start
```

For an installed build, use `npx expo prebuild --platform android --no-install` followed by `npm run android` with the Android SDK and an emulator or phone, or `npm run ios` on macOS with Xcode. Use a native build to check background audio; a Metro export produces bundles, not an APK or IPA.

Repeat Android prebuild after every `npm ci`. Expo autolinking compiles `expo-audio` from source so `plugins/withMintDsp.js` can install a Media3 PCM processor for the equalizer, headroom, stereo, contour, compressor and limiter, and for the voice slider in Sing mode. On iOS the same plugin adds an audio tap (`plugins/dsp/MintTap.m`) with the same steps in C, which joins a song only once a setting would change its sound. Change the Java and C versions together. Review the patch points when upgrading Expo Audio. Expo Go has neither and shows those controls as unavailable.

Use a Mint server built from this checkout with browser authentication and playback enabled. Enter its HTTPS origin, not `/app` or the Metro address. The server must allow its public origin. A physical phone cannot use your computer's localhost. Use a trusted certificate and configure Mint's MP3 compatibility service for iOS. For local development only, loopback and Android emulator host `10.0.2.2` are accepted where the OS permits HTTP.

## Fast UI iteration in a browser

For layout and styling work, run the listener with React Native Web at phone size, with hot reload. Use the emulator or a device build for audio services, DSP and gestures.

```sh
npm run web            # Metro + fictional fixture + same-origin proxy on http://127.0.0.1:8097
npm run web:shots -- shot:home "tap:Your Library" shot:library dump
```

Sign in with server `http://127.0.0.1:8097`, `demo@example.test` / `demo`. The proxy puts the bundle and `/api` on one loopback origin, so the listener's same-origin checks hold. On web, Metro swaps SecureStore, SQLite and Haptics for the loopback-only stand-ins in `scripts/web/`. Native bundles never use them.

To check against real data or the web app, run a second proxy without Metro. For a real server, name it explicitly over HTTPS and use your own account. Playing records history, and likes and queue edits are real.

```sh
MINT_PREVIEW_NO_METRO=1 MINT_PREVIEW_API=https://music.example.com MINT_PREVIEW_PORT=8095 npm run web
MINT_PREVIEW_URL=http://127.0.0.1:8095 MINT_PREVIEW_EMAIL=you@example.com MINT_PREVIEW_PASSWORD_FILE=~/.mint-password npm run web:shots -- shot:app-home
MINT_PREVIEW_URL=https://music.example.com MINT_PREVIEW_EMAIL=you@example.com MINT_PREVIEW_PASSWORD_FILE=~/.mint-password npm run web:shots -- --web shot:web-home
```

`--web` drives the browser app at the same 390×844 viewport, for side-by-side comparison. `npm run visual:rust` also serves `apps/web/dist` at `http://127.0.0.1:8098/app`. Steps are `shot:<name>`, `tap:<label>` (the topmost visible match), `wait:<ms>`, `go:<path>`, `scroll:<px>`, `dump` (lists visible controls) and `url`. Screenshots and saved sessions go in `.expo/visual/web/` (ignored). Playwright uses the cached `chromium_headless_shell`. Without root, unpack `libnspr4` and `libnss3` with `apt-get download` and `dpkg-deb -x` into `~/.local/chromium-libs`, or set `MINT_CHROMIUM_LIBS`.

## Android visual feedback

Use a dedicated AVD named `Mint` with Expo Go for SDK 55. The helpers default to `emulator-5554`; set `MINT_EMULATOR` to another emulator serial if needed. When the emulator runs on Windows and the repository is in WSL, set `MINT_ADB` to the mounted path of the Windows SDK's `platform-tools/adb.exe`. Windows localhost forwarding must reach WSL ports 8081 and 8099.

Run `npm start -- --localhost --port 8081` and `npm run visual:server` in separate shells. The latter serves fictional metadata, generated covers and a synthesized test tone on loopback. It never contacts a Mint installation. From another shell:

```sh
npm run visual -- open
# Dismiss Expo Go's first-run menu, then on the empty sign-in screen:
npm run visual -- demo
# From the preview Home screen:
npm run visual -- tour
npm run visual -- tap "Your Library"
npm run visual -- capture library-review
```

`open` configures ADB reverse forwarding. `demo` enters `http://127.0.0.1:8099`, `demo@example.test` and `demo` using Android's accessibility labels. Skip it if already signed in. `tour` captures Home, Search, Library and a sample album and goes back. Screenshots stay in `.expo/visual/` (ignored); use only fictional data and keep this Expo Go installation dedicated to Mint. Use a native app build, not Expo Go, to verify the background audio service and lock-screen integration.

### Standalone Android preview with real Rust services

On Linux/WSL, use JDK 17, Android SDK 36, Build Tools 35 and 36, NDK 27.1.12297006 and CMake 3.22.1. The following is a **local x86_64 test build**, not a distribution artifact. Its Gradle init script permits HTTP only to `127.0.0.1` and is not used in normal builds. Run from `apps/mobile`:

```sh
npx expo prebuild --platform android --no-install
(cd android && NODE_ENV=production ./gradlew -I ../scripts/preview.gradle :app:assembleRelease -PreactNativeArchitectures=x86_64)
adb -s emulator-5554 install -r android/app/build/outputs/apk/release/app-release.apk
```

For Windows ADB from WSL, use `"$MINT_ADB"` with a Windows-readable APK path. The installed preview runs without Metro.

The test server needs Rust, protobuf, PostgreSQL with `pg_trgm` and `pg_config`, Redis, `argon2`, FFmpeg and curl. It uses a new temporary PostgreSQL cluster with a private Unix socket, a loopback Redis on 63888, media on 50188 and the API on 8098. It does not use the installed server, provider accounts or real music.

```sh
export CARGO_TARGET_DIR="$(cd ../.. && pwd)/.mint-ci/target"
cargo build --locked --manifest-path ../../services/media-rs/Cargo.toml
cargo build --locked --manifest-path ../../services/api-rs/Cargo.toml
npm run visual:rust
# In another terminal, on an empty sign-in screen after launching:
npm run visual -- native
npm run visual -- demo rust
npm run visual -- tap "Your Library"
npm run visual -- tap "Liked Songs"
npm run visual -- tap "Sunrise"
npm run visual -- capture rust-playback
```

Stop the Rust fixture with Ctrl+C. A new run has a new database, so sign in again. The Rust fixture has two generated test tones, not the illustrated albums used by `tour`.

## Releasing the Android app

`./build-apk.sh` writes `dist/android/mint-<version>-<build>.apk`. The build number is the time of the build in minutes; Android, the server (`GET /api/app`) and the app's **Update Mint** row all compare it, so keep the file name. `--out DIR` puts it in another folder. Nobody releases it by hand: the launcher runs this script and offers the result, see [self-hosting](../../docs/self-hosting.md#phone-and-windows-apps).

## Android Auto

Mint puts Liked Songs, Playlists, Stations and Downloads on the car screen, with the normal playback buttons and "play … on Mint" by voice. There is nothing to switch on in Mint. It lists only songs that are ready to play and never adds music. The screen shows the first 100 songs of a list; playing it goes on to 1,000. `plugins/withMintCar.js` installs the car service, so rebuild with `./build-apk.sh --clean` after updating an older checkout.

Android Auto hides apps that did not come from a store. Once per phone, open Android Auto's settings, tap **Version and permission info** ten times, then turn on **Unknown sources** under **Developer settings** in the menu. `src/features/car/host.ts` answers the car and starts without opening the app. To test without a car, use Google's [Desktop Head Unit](https://developer.android.com/training/cars/testing/dhu): try it with the app closed, signed out and offline. CarPlay is not included.

### Cars on plain Bluetooth

Without Android Auto, the car shows the song and its album. Its **Browse** button, if it has one, opens Mint's same four lists; Android lets a car wait three seconds for a list, so Mint keeps the last ones on the phone (`plugins/car/MintCarLists.kt`). Play, pressed in the car or on headphones, also starts Mint when it is closed, as long as it was the last app to play music (`plugins/car/MintPlayButton.kt`). Many cars press play when the volume is turned up. After **Force stop** in Android's settings, Mint has to be opened once.

## Home screen widget

Android's widget list offers one Mint widget: cover, play, next and like on the cover's own colour. It copies the lock screen and uses the same buttons. With nothing loaded, Play opens Mint and carries on with the last queue. `plugins/withMintWidget.js` installs it, so rebuild with `./build-apk.sh --clean` after updating an older checkout. On a phone, check it while playing, paused, after swiping Mint away and after signing out (it must forget the song). There is no iPhone widget.

## iPhone lock screen

`plugins/withMintRemote.js` swaps Expo Audio's lock screen code for `plugins/remote/MediaController.swift`: previous and next work on Mint's queue, also from headphones and cars. The heart, gapless lining up, speakers (Google Cast) and crash reports are Android only. [iPhone builds](../../docs/ios-builds.md) lists what still has to be tried on a phone.

## Architecture

- `App.tsx` owns a single authenticated listener, audio engine, connectivity monitor and sync lifecycle. `Navigation.tsx` keeps a native stack per tab, with a persistent mini player. `model.ts` defines the boundary between screens and services; position is in seconds, track duration in milliseconds.
- `POST /api/app-auth/login` runs Rust's existing account, password and rate-limit checks. The returned member session lives in SecureStore. `GET /api/browser-auth/session`, which the app calls at launch, on foreground and on reconnect, extends a session in use to 30 days from now. Only an HTTP 401 ends it, never the phone's clock. The Rust adapter routes app bearer requests through existing session checks; the phone does not store a password or send credentials to artwork providers.
- `client.ts` uses a random SQLite namespace and download folder for one person on one server. When a session ends by itself only the token goes: the same person signing in again gets their downloads, queue and unsent likes back, and anyone else signing in clears them. Cached reads survive network failures and a stopped or restarting server (502, 503, 504 and Cloudflare's 520-530 count as offline), but never override any other HTTP answer. The queue and download manifest persist locally. A download goes to a temporary file, is checked and moved into app storage, then added to the manifest. Playback prefers that file. Press and hold a song to download or remove it. Download on an album, playlist or Liked Songs keeps that list: `features/library/downloads.ts` saves only which lists are kept and works out what is missing, so it goes on after leaving the page, a lost connection or a restart, and picks up songs added later (when the page opens, or every 15 minutes while Mint runs). Each song also keeps its cover (a file), lyrics and volume level (in the read cache): `features/library/extras.ts` fetches them after the audio, slowly because the server limits lyrics requests, and asks again a day later for a level that was not measured yet. `client.url()` returns the saved cover when there is one. Lists wait for Wi-Fi unless the listener allows mobile data for now or turns off **Download on Wi-Fi only**; one song asks first. **Keep music ready offline** on the Downloads page keeps the last 50 songs played and the newest likes, on Wi-Fi only and up to 2 GB: the same module does it as a hidden list (`auto`) that also lets songs go again. **Data saver** in Settings streams a small copy (64 kbps Opus, 96 kbps MP3 on iOS) on mobile data; the song itself plays when the server has no copy within 8 seconds. Downloads always keep full quality. The Downloads page shows the space used and removes everything at once. Downloads are copies of playable library tracks, **not** acquisition requests; only downloading a catalog album first adds its missing songs, as pressing Play on it does.
- Cached reads live in `answers.db`, apart from the records in `listener.db`: at most 40 MB, the longest unopened go first, and what downloads need stays. If that file breaks, a new one takes its place. Songs that were fetched ahead stay after they play, up to 500 MB and three days. Downloads → Saved as you listen clears both.
- Likes are optimistic and durable. Pending changes collapse to the most recent intent per song. Listening history retries with stable event IDs and respects private sessions. Both queues retry on reconnect, foreground or timer. Offline, Home and Search show the Downloads page (lists, artists, songs) and songs that are not on the phone are dimmed; album, artist, playlist and station pages play their downloaded songs. Other network mutations require a connection. Live controls, providers and Jams depend on the server; a Blend opened before still shows, and plays its downloads. Signing out removes the session, downloads, local records and pending changes. Offline sign-out cannot revoke the server session immediately.

## Device acceptance

Use an isolated instance with fictional members and generated audio. Check sign-in, request access, catalog vs library results, explicit requests, collaborative editing, imports and device handoff. Download a playlist, leave the page, lock the phone, switch between Wi-Fi and mobile data, force quit and reopen: it should finish each time. Disconnect, reopen, search Downloads and play a track. Toggle likes twice and reconnect. Confirm the final intent on the server. Check lock-screen transport, Next and Previous on a Bluetooth headset and in a car (also with the screen off and during DJ speech), interruptions, that music pauses when wired or Bluetooth headphones or the car disconnect (also during a crossfade or a skip), large text, swipe-back and queue continuity on both platforms. Sign out and confirm a second member sees no previous queue or downloads.
