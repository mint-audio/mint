# Music imports

## Without any setup

Under **Settings → Music imports** on the web, or **Settings → Music imports** in the phone app, members can always bring music over without an account or any credentials on the server:

- paste one `Artist - Title` per line;
- choose exported files: CSV or tab-separated tables with song and artist columns, M3U playlists, or the `Playlist1.json` and `YourLibrary.json` files from Spotify's own data download. A list named Liked Songs becomes likes; every other list becomes a playlist;
- choose the listening history files Spotify sends on request (`StreamingHistory_music_0.json`, or `Streaming_History_Audio_….json` from the extended history), after unzipping. Only the song, the time and the length of each play are read; private sessions and plays under 30 seconds are left out. The 2,000 most played songs count: Mint downloads the 200 at the top that were played three times or more, and adds the plays of the others when it already has the song. Bringing the same file over again adds nothing twice.

These are plain file formats, so nothing here connects to another service. Songs Mint cannot match are listed afterwards, where **Find it** searches for the right one.

## From another service

[Plugins](plugins.md) bring music over from other services, each for its own. The import page offers what the installed ones can do: reading a link to a public playlist, or signing in and picking from a whole library. Without such a plugin the page only asks for songs and files.

Links are read once from the pages a service shows to anyone. If a service changes its page, links stop working until its plugin is updated; lists and files do not depend on it. [Writing plugins](writing-plugins.md#bringing-music-over) says how to make one.

## Spotify

Install **Spotify** under **Admin → Plugins**, or with `mint plugins install spotify`. Links to public playlists and albums work right away (at most the first 100 songs). Signing in, for liked songs and whole libraries, needs an app of your own at Spotify:

1. Create a Web API application in the [Spotify developer dashboard](https://developer.spotify.com/dashboard) with the redirect address that the plugin's settings show. It is `/api/oauth/spotify/import/callback` on your Mint origin.
2. Enter its client ID and secret in the plugin's settings. Mint stores the secret encrypted with `ENCRYPTION_KEY`, so keep that key with your backups.
3. Members sign in under **Settings → Music imports**, choose what to bring, and Mint forgets the sign-in when the lists are read.

The import copies names once. It does not stream Spotify audio or stay connected to an account.

Spotify import was a part of Mint before version 3.11. `mint update` installs the plugin on servers that used it and hands it the credentials that were set up, whether in the admin panel or as `SPOTIFY_CLIENT_ID` and `SPOTIFY_CLIENT_SECRET`.

Development mode follows Spotify’s account allowlist and playlist ownership/API restrictions. Use extended mode only if Spotify approved that application for extended access. An inaccessible playlist is not an empty playlist. Spotify’s [redirect requirements](https://developer.spotify.com/documentation/web-api/concepts/redirect_uri) apply; use a supported HTTPS origin or documented loopback exception.

## Missing songs

Missing audio depends on acquisition permissions and verified source matching. Uploading a file for a missed song additionally requires a reachable HTTPS origin and compatible FFmpeg and ffprobe.
