# Mix

Mix makes a DJ set out of somebody's own songs. It is a plugin of Mint's own, and needs the plugin Karaoke with Demucs or RoFormer (see [self-hosting](self-hosting.md#features-to-turn-on)). How it chooses, mixes and plays is in the plugin's own README. This page is what Mint itself does for it.

- **Places.** Its page stands between Search and Your Library. "Start a mix from this song" and "Mix it" are in the menus of songs, albums, artists, playlists and the queue, and its mixes are on the page of their playlist. All of it comes from `feature` in its `plugin.json`, and is gone without the plugin. See [feature plugins](feature-plugins.md#12-pages-of-a-plugins-own).
- **The DJ**, a plugin of its own, asks through Mint a plugin with `"dj": true` for a set when nobody asks it for anything. On the web it speaks over the start. Without such a plugin, or while no set is ready, it plays a set of songs.
- **Old addresses.** `/api/player/mixes…` leads to the plugin's own calls `mixes…` (`services/api-rs/src/plugins/feature/mixes.rs`), for apps that are already installed and for the tools of AIs. Without the plugin the list says `{"able": false, "mixes": []}` and everything else is not there. `/app/mix` is the plugin's page.
- **Rights.** The plugin knows no playlists: Mint says which ones somebody is on, which they can change and which songs they can play, each time.
- **Moving.** An update from a Mint with Mix built in installs the plugin, and Karaoke with it, if anybody has a mix. The table `music_mixes` stays as it is, and the plugin copies it once.

Your Weekly Mix and the shuffle that lets songs flow into each other are Mint's own and need no plugin.
