# Music imports

## Without any setup

Under **Settings → Music imports** on the web, or **Settings → Music imports** in the phone app, members can always bring music over without an account or any credentials on the server:

- paste a link to a public Spotify playlist (at most its first 100 songs), or to a playlist of a plugin's service where the plugin can read links (at most 500);
- paste one `Artist - Title` per line;
- choose exported files: CSV or tab-separated tables with song and artist columns, M3U playlists, or the `Playlist1.json` and `YourLibrary.json` files from Spotify's own data download. A list named Liked Songs becomes likes; every other list becomes a playlist;
- choose the listening history files Spotify sends on request (`StreamingHistory_music_0.json`, or `Streaming_History_Audio_….json` from the extended history), after unzipping. Only the song, the time and the length of each play are read; private sessions and plays under 30 seconds are left out. The 2,000 most played songs count: Mint downloads the 200 at the top that were played three times or more, and adds the plays of the others when it already has the song. Bringing the same file over again adds nothing twice.

Links are read once from the pages those services show to anyone. If a service changes its page, links stop working until Mint or the plugin is updated; lists and files do not depend on it. Songs Mint cannot match are listed afterwards, where **Find it** searches for the right one.

The rest of this page is optional: it lets members sign in to Spotify and pick from their whole library.

## Spotify import

Mint can import library or playlist metadata once, then match it against the Mint library or resolve missing recordings using its acquisition rules. It does not stream Spotify audio or maintain a continuous Spotify account link for this import.

1. Create a Web API application in the [Spotify developer dashboard](https://developer.spotify.com/dashboard) and configure the redirect URLs shown in **Admin → Spotify**. The browser import callback is `/api/oauth/spotify/import/callback` on your Mint origin.
2. Set the client ID and secret in the admin panel, or supply `SPOTIFY_CLIENT_ID` and `SPOTIFY_CLIENT_SECRET` privately to `mintd`. The launcher reads these from `config/mint.env`. Store the `ENCRYPTION_KEY` with your backups if credentials are saved in the database.
3. Members start or resume the import under **Settings → Music imports**.

Development mode follows Spotify’s account allowlist and playlist ownership/API restrictions. Use extended mode only if Spotify approved that application for extended access. An inaccessible playlist is not an empty playlist. Spotify’s [redirect requirements](https://developer.spotify.com/documentation/web-api/concepts/redirect_uri) apply; use a supported HTTPS origin or documented loopback exception.

Missing audio depends on acquisition permissions and verified source matching. Audio upload recovery additionally requires a reachable HTTPS origin and compatible FFmpeg and ffprobe.

Imports that signed members in with Google are no longer offered. One that was still waiting ends with a note to paste a link to the playlist instead.
