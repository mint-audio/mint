# Jams

A Jam is a shared listening session between Mint users: a host starts it, others join with a short code (link/QR encode the same code), and everyone's player follows one queue and one playback state. It replaces nothing in the older host-device parties; `services/api-rs/src/parties.rs` is unmounted and unrelated.

## Rules

- Up to 32 active members; a user is in at most one active Jam (creating or joining leaves the previous one).
- The host can allow/deny guests adding songs (`guestsCanAdd`, default on) and controlling playback (`guestsCanControl`, default off), remove members, move or remove any queued song (guests only songs they added, while they may add), rotate the code, rename and end the Jam.
- Anyone can leave. When the host leaves, whoever has been there longest (`nextHostId`) becomes the host and the music goes on; the Jam ends when nobody is left. "End for everyone" is the host's separate choice.
- Only playable Mint library tracks (ready/analyzing with an available file) can be queued; each entry records who added it. Songs that are not ready yet are left out of an add or replace; it fails only when none can play. Uploads are private to one person, so they stay out too, even when their owner adds them. Limits: 500 tracks per request, 2000 queue entries. While in a Jam, playing any song, album, artist, playlist or radio replaces the Jam queue (for hosts and guests with control); guests without control add to the queue instead, if allowed: the whole list, or just the song they tapped. Songs found later (see `import-store.ts`) join the Jam too, whoever changes the song meanwhile. What a guest was waiting for before they joined, and what anyone was waiting for when the Jam ended, only joins the library. The rule is `jamPick` in `apps/web/src/browser/jam-state.ts`, used by both apps.
- A Jam ends after 6 hours without changes (idle expiry is extended by every mutation) when the host ends it, or when the last person leaves.

- A friend without an account can open the same invite in a browser, type a name and add songs, unless the host turns that off (`visitorsCanAdd`, default on; it also needs `guestsCanAdd`). They hold nothing but the code: no session, no audio, only first names, and it ends with the Jam or a new code. Their songs carry `jam_queue.visitor_name` (migration `0020_jam_visitors`), appear as `addedBy: {userId: "visitor:<name>", name}`, and only the host can change them.

## API (cookie session, same Origin/rate-limit rules as `/api/music/*`)

`JamView` = `{id, code, name, hostId, isHost, nextHostId, role, settings:{guestsCanAdd,guestsCanControl,visitorsCanAdd}, members, queue, playback:{entryId,playing,positionMs,updatedAtMs}, reactions, serverNowMs, revision, expiresAt}`.

| Endpoint | Notes |
| --- | --- |
| `POST /api/jams {name?}` | 201 `JamView`; default name `"<First name>'s Jam"` |
| `GET /api/jams/current` | `{jam: JamView \| null}` |
| `GET /api/jams/{id}?since=<rev>&wait=1` | `JamView`, or `{unchanged:true,revision,serverNowMs}` after up to ~20s; 404 non-member, 410 `{ended:true}` ended/expired/left/removed |
| `GET /api/jams/preview/{code}` | any signed-in user with the code: `{id,name,hostId,guestsCanAdd,members:[{userId,name}]}`, host first; 404 bad/rotated code or ended Jam |
| `POST /api/jams/join {code}` | idempotent for members; 404 bad/rotated code, 409 full |
| `POST /api/people/invites {kind:"jam",id,userId}` | anyone in the Jam asks a member in by name (`member_invites`, migration `0030`); they see it on Home through `GET /api/people`. Joining or `DELETE /api/people/invites/{id}` clears it |
| `POST /api/jams/{id}/leave`, `/end` | `{ok:true}`; `end` is host only, a host who leaves hands the Jam to `nextHostId`, or ends it when that is null. Servers without `nextHostId` in the view end the Jam instead, so the apps only offer the host "End Jam" there |
| `POST /api/jams/{id}/queue` | `{op:"add",trackIds,playNext?}`, `{op:"remove",entryId}`, `{op:"move",entryId,toIndex}`, `{op:"clear"}` (needs playback control; drops everything after the playing song), `{op:"replace",trackIds,startIndex?}` (needs playback control; replaces the queue with up to 500 playable tracks and starts playing) |
| `POST /api/jams/{id}/playback` | `{action:"play"\|"pause"\|"seek"\|"next"\|"previous"\|"jump"\|"ended",positionMs?,entryId?}` |
| `POST /api/jams/{id}/react {emoji,from}` | any member, one of the view's `reactions`; `from` is any id of the sending device (up to 64 bytes), so it can skip its own. Held in memory for 10 seconds and never stored. A poll with `&seen=<id>` returns newer ones as `reacted:[{id,emoji,from}]`, also in an `unchanged` answer; begin with the view's `serverNowMs`. Servers without `reactions` in the view refuse `seen` |
| `POST /api/jams/{id}/settings` | host: `{name?,guestsCanAdd?,guestsCanControl?,visitorsCanAdd?}` |
| `POST /api/jams/{id}/code {rotate:true}` | host: new code, old code stops working |
| `POST /api/jams/{id}/members/{userId}/remove` | host only; also replaces the code, so the old one can't bring them back |
| `GET /api/jams/visit/{code}` | no account: `{open:true,name,hostName,playing,queue}` from the playing song on (21 songs), or `{open:false}` when the host lets no visitors in (the browser then asks to sign in); 404 as for `preview`. Limited by address, as are the next two |
| `GET /api/jams/visit/{code}/search?q=` | no account: the public library search (`/api/library`) |
| `POST /api/jams/visit/{code}/add {name,trackId}` | no account: adds one song at the end; 403 when not open |

Clients compute the current position as `positionMs + (playing ? clockNow - updatedAtMs : 0)`, correcting `clockNow` with `serverNowMs`. `ended` (+`entryId`) may be sent by any member and only advances when `entryId` is still current and playing, so several clients reporting the same track end is safe. Every change bumps `revision` and wakes long-pollers on the same API instance (others recheck every 5s). Long polls hold no database connection while waiting.

## Data

Schema (in `services/bootstrap-rs/migrations/0000_init.sql`): `jams`, `jam_members` (partial unique index enforces one active Jam per user) and `jam_queue`. Logic and tests: `services/api-rs/src/jams.rs`, `jams_tests.rs`.

## Single audio device

Each member plays the Jam on one device at a time. `jam_members.audio_device` / `audio_device_name` (migration `0006_jam_audio_device`) record it, and the view exposes it as `members[].audioDevice`. `POST /api/jams/{id}/audio-device` `{deviceId, name}` claims it (empty `deviceId` releases). The browser that starts a Jam claims it. An invite asks: "Listen here too" claims, "Just add songs" doesn't, and "Play on this device" in the Jam panel changes it later. Joining again after leaving starts without a device. Other devices keep following the Jam but are muted.

Starting a Jam carries the host's queue (from the playing song, library songs only, up to 500) into the Jam via the `replace` op and keeps position and paused state (`seedJam`, used by both apps). When a Jam ends or you leave, the local queue is cleared.

## On the phone

The people button in Now Playing starts a Jam with the current song, then shows its QR code (drawn on the phone), code and people. The phone doesn't take part in the audio-device choice above. It plays the Jam itself unless the listener chose "Just add songs" or turned off "Play on this phone"; the phone remembers that for that Jam, loads no audio, and shows the song's progress from the clock. A quiet phone that is open also reports `ended` 10 seconds late, so a Jam nobody is playing still moves on. It gives its player the current song and the next 24, so playback carries on behind the lock screen, and reports `ended` when it moves on. Android pauses JavaScript timers there, so polling and syncing (`apps/mobile/src/features/social/jam.tsx`, rules in `follow.ts`) also run on the player's own reports. Repeat, crossfade and speed wait until the Jam is over. Next and previous on the lock screen or in a car act on the Jam; pausing there only pauses this phone, until Play picks the Jam up where it is. A locked phone also plays on through a short gap in the connection; with the app open, going offline lets go of the Jam until it is back.
