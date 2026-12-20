# Connected devices

One account has one player. While music plays on any signed-in device, every other browser and phone shows that song, its playhead and its volume, and their play, pause, skip, seek, shuffle, repeat, volume and sleep timer controls act on the playing device. Choosing a song on a phone while another device is playing starts it there. Queue and Lyrics show the playing device too, and songs can be reordered, removed, added or started in its queue. **Devices** in the player shows where the music plays and its volume, and moves it with one tap; use **Settings → Devices** to name or disconnect one. A browser is called something like “Chrome on Windows” until someone renames it, and remembers its new name. Disconnecting ends that device's sign-in. A browser or phone drops off the list shortly after Mint closes on it, so use **Sign out everywhere else** for a lost device.

Moving playback preserves the queue, selected track, and playhead. The source stops only after the receiving player confirms playback. If autoplay is blocked, press Play once on the receiving device. A device must have Mint open, or be playing music in the background, to be controlled. An Android phone also keeps answering for ten minutes after it is paused in the background; iOS stops the app instead. While another device plays, an Android phone that has had Mint open shows its song on the lock screen, where the buttons and volume keys control that device, until it stops or has been paused for ten minutes.

## Play together

The plus beside a device in the **Devices** list plays the same there too, in step; tap it again, or pause on that device itself, to stop. The controls, also the ones on that device, act on the device that leads. Choosing a device by name still moves playback.

- A device told to play along (the `along` command) follows whichever of your devices leads: `packages/client/src/along.ts`, used by browser and phone. It reports `along: true`, so it is never shown as the playing device, never sends its queue to others, and saves no history.
- Every device measures the server's clock with `GET /api/devices/clock`. While another one plays along, the leading device reports `startedAt`, when its song began on that clock, and the server adds `nextId`. Followers jump when they are far off and otherwise change speed by up to 4%. Without a shared clock (an older server) they stay within about a second and a half.
- Every member has a page (`GET /api/people/{id}`, `services/api-rs/src/profiles.rs`): name, photo, followers, whom they follow, the playlists they show and, only if they turned it on (`users.share_artists`), the artists they played most in the last four weeks. A playlist shows only while its owner says so (`music_collections.on_profile`, off by default, never a smart one); then everyone on this Mint can open, play and save it, as a listener. People are found by the start of a name (`GET /api/people/find?q=`); nothing lists everyone.
- Another member can lead instead (`along.join(userId)`). Only members who turned on "Show what I’m playing" in Settings (`users.share_listening`, off by default, never in a private session) are listed in `GET /api/people` and answered by `GET /api/people/{id}/playing`, which the player asks every three seconds. The player then keeps its own controls and history, and reports `with`, so nobody is offered someone who only plays along.
- What a Bluetooth speaker adds after the phone or browser hands over the sound can't be measured, so it may still echo beside another device. A phone left paused and locked for long joins again when Mint is opened.

## Speakers and TVs

The **Devices** list also offers Google Cast speakers and TVs on the same Wi-Fi: each by name in the Android app, and as **Speakers and TVs** in Chrome and Edge (Mint must be open over HTTPS). iPhone and Safari offer **AirPlay**. The phone or tab keeps the queue and all controls, so it must stay open; with Android the screen may be locked.

- A Cast speaker fetches each song from Mint itself, so it must reach the address Mint is open at: not `localhost`, and not a name or certificate only your own devices know. If it can't, the music returns to the phone or tab with a message.
- It has no sign-in. `POST /api/player/cast/{track id}` gives the player a link that plays that one song for six hours, and only while that player stays signed in. `?format=mp3` follows when a speaker refuses the original.
- Equalizer, crossfade, speed, Sing and the DJ's voice don't reach a Cast speaker. Its volume is its own; the phone or tab gets its own back afterwards.
- The speaker stands in for the local player: `apps/web/src/lib/cast.ts` as an audio element, `apps/mobile/src/features/devices/cast.ts` as an Expo player (native side in `apps/mobile/plugins/cast`). Google's script loads only when the Devices list is opened.

## How it stays fast

- Every device's state is published through Redis to the realtime WebSocket (`/ws`). Browsers and the mobile app both listen to it, so nothing is polled for. Apps fetch their one-minute ticket from `/api/realtime/ticket` with their `ma_` session; `MINT_API_APP_ORIGINS` extends that to a development preview. Both keep the socket with `packages/client/src/live-socket.ts`: it pings every ten seconds and replaces a connection that stops answering.
- Each device keeps one long poll open. A command is returned in that open response, so it needs one trip to the device. Android pauses timers behind the lock screen; the phone's poll loop does not depend on them.
- Controls show their result at once. Reports sent before the command landed are ignored until the device confirms, and a refused command puts the old state back (`apps/web/src/lib/playback-sync.ts`, shared by web and mobile).

`GET /api/devices/{id}/queue` returns the next 200 songs, starting with the current one, as `{index, total, trackIds}`. A `queue-edit` command names a song by its place in the whole queue plus its `trackId`, so it works for any queue and is refused when the queue changed. `packages/client/src/device-queue.ts` loads and edits it for web and mobile.

A device reports its sleep timer as `sleepAt` (UTC milliseconds, -1 for the end of the song, null for none) and takes a `sleep` command in minutes. One that leaves `sleepAt` out has no timer, so others hide it. The timer moves along with the music. Other sound settings belong to each device and are hidden on a phone that controls another one.

Device changes are account- and session-scoped. The Rust API and realtime gateway preserve command ordering, bounded lifetimes and acknowledged transitions. Browser queue metadata is a bounded window even when the underlying queue is large. Device control never acquires songs.
