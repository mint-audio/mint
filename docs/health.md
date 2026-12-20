# Health

Every Mint app reports its errors and basic usage to your own server. Nothing goes anywhere else. Administrators see it in **Admin portal → Health**.

| Part | File |
| --- | --- |
| Tables | `services/bootstrap-rs/migrations/0002_telemetry.sql` |
| Routes, grouping, scrubbing and the AI prompt | `services/api-rs/src/telemetry.rs` |
| The reporter shared by web and mobile | `packages/client/src/telemetry.ts` |
| Web reporter and admin page | `apps/web/src/browser/health.tsx`, `health-admin.tsx` |
| Mobile reporter | `apps/mobile/src/services/health.tsx` |
| Android hard crashes | `apps/mobile/plugins/crash/MintCrash.kt` |

## What is collected

- **Errors** from the web app, the mobile app, the API (every 5xx answer), background jobs and remote workers. Repeats of the same error are one issue with a count.
- **Usage**: how often each app and page is opened.

Mint also puts **notices** in the same list, such as a plugin that has better copies of songs, with a button to the page where you decide. They don't count as errors and are never in the fix prompt.

Some crashes end the Android app before JavaScript can act: native code, the UI thread, a freeze, or Android closing the app while it is on screen. Those are noted on the phone and sent the next time Mint opens, with the screen it happened on. Native crashes, freezes and memory closures need Android 11 or later. iOS hard crashes are not collected.

Email addresses, tokens and ids are removed before an error is stored.

## Critical

Failures that keep somebody from hearing music are marked **Critical** and come first, on the page and in the prompt: a song that couldn't be added, a refused or failed answer while one was asked for or played, and every crash. The listener doesn't see any of that. A pressed song shows in the player with a loading bar while what plays now plays on, short hiccups are tried again without a word, and a song Mint can't get is dimmed. An issue about songs names the latest ones; the prompt doesn't. New failures show up within a minute or two.

## Storage

The page shows what the songs take and what is free on the drive with the Mint home. Downloads pause when less than 5 GB is free (a tenth of a drive under 50 GB), because the database usually shares that drive, and continue by themselves once there is room. Library growth stops earlier, at three times that. Music keeps playing.

Every 15 minutes Mint compares the downloaded files with its songs. A song whose file has gone is downloaded again, and files left behind by a replaced or broken download are deleted after a day. If most files are missing, the drive is probably not connected, so nothing is changed and the `mintd` log says so. Your own music library is never touched, and files of songs Mint doesn't know are kept.

## Saved on this server

How often Mint already had an answer from outside: artists, albums, songs, charts, searches, pictures and lyrics, over the last seven days. A hit was answered from Mint's own copy, also when a newer one was being fetched behind it. A miss had to be fetched first, or couldn't be.

`services/cache-rs` keeps the copies, in `cache/` in the Mint home. Each sort has its own lifetime, and what stays the same is asked for less and less often. Popularity decides the rest: artists, albums and charts that people open often are read again before they grow old, and when a folder is full the least used things go first. `MINT_CACHE_DIR` sets the second folder; without it those copies last until a restart. The counts are in `cache_days` (`services/api-rs/src/kept.rs`).

## Where songs come from

When several sources have a song, Mint asks them all at once for a moment, takes the best one by the rules in **Admin portal → Plugins → Sources**, and goes on with the next if that one fails. `services/api-rs/src/sources` does this for all songs. Two tables keep what it learned: `source_days` has the sums of each source and volunteer for a day (answers, downloads, time until the first bytes, speed, quality, and files that were worse than announced) and is cleaned after 90 days; `song_choices` has the last choice for each song, which is what **Why this one?** shows, and when Mint looks for a better copy again. Quality is measured from the file, never taken from what a source says. With a single source nobody is asked and nothing is slower.

## Fixing an issue

**Copy prompt** gives an AI agent what it needs to investigate, reproduce and fix the selected issues. The arrow beside it offers a short prompt, one line per error for up to five errors, for an agent that already knows Mint. Neither holds names or email addresses. Mark an issue resolved when it is fixed; it opens again by itself if the error returns.

## The server itself

The card at the top says **The server is working**, or what needs attention: a part that stopped or keeps stopping in the last day, an update that failed, an old or failed backup, low space, a sign-in that expired, an app that couldn't be built, or a [plugin](plugins.md#sources) whose update was undone, that can't be used, or whose source has been out of reach for a week. The supervisor (`mint service install`) writes this to `run/server-status.json` in the Mint home at least once a minute, and the API reads it (`MINT_SERVER_STATUS`). Without the supervisor the card says that nothing is watching Mint. If Mint is down altogether, so is this page: use `mint status` and the `logs` folder.

A plugin that fails, or whose sign-in expired, is named here with the command that helps.

When a new version is available the card shows what changed and **Update tonight**. That only creates `run/update-request` (`MINT_UPDATE_REQUEST`); the supervisor decides what to install, in its quiet hour, with the usual backup and automatic way back. It tries once for each request. With `auto_update = "apply"` updates install by themselves and there is no button, except to retry one that failed.

If the server [builds the Android or Windows app](self-hosting.md#phone-and-windows-apps), a line for each says which version it offers and when that was made, or that a new one is being built.
