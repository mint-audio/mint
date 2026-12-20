# Mint

Your own music server. Play the music you have, add more through plugins, and listen together with the people you like.

**[See what it can do](https://mint-audio.github.io/mint-plugins/)** · [Plugins](https://mint-audio.github.io/mint-plugins/plugins/) · [Install](#install)

- **Any source.** Plugins bring music from anywhere. Free music, with songs under open licenses, is there from the start. Or use none.
- **More than a list of songs.** A DJ that picks and explains, lyrics to sing along to, mixes on one beat, Jams with friends.
- **Everywhere.** In the browser, on Android and on Windows.
- **Yours.** Your files are only ever read, and nobody gets in unless you say so.

## Screenshots

### In the browser

<img src="docs/screenshots/web-home.webp" alt="Home in the evening: playlists, what was played lately and mixes made for you, with a song playing at the bottom" width="49%">
<img src="docs/screenshots/web-search.webp" alt="A search with its best match, more songs and their artists" width="49%">
<img src="docs/screenshots/web-album.webp" alt="An album page with its songs, and below them the source, the license and whom to credit" width="49%">
<img src="docs/screenshots/web-jam.webp" alt="A Jam with three people: the songs in the queue and who added each of them" width="49%">

The same page in three of the [themes](docs/themes.md): Hi-Fi, Arcade and The Press.

<img src="docs/screenshots/web-theme-hifi.webp" alt="Home as a walnut hi-fi with cream colors" width="32%">
<img src="docs/screenshots/web-theme-arcade.webp" alt="Home as a neon arcade screen" width="32%">
<img src="docs/screenshots/web-theme-press.webp" alt="Home as a printed newspaper" width="32%">

### On your phone

<img src="docs/screenshots/app-home.webp" alt="Home in the phone app" width="24%">
<img src="docs/screenshots/app-now-playing.webp" alt="The player with a large cover" width="24%">
<img src="docs/screenshots/app-lyrics.webp" alt="Lyrics that follow the song, the current line lit up" width="24%">
<img src="docs/screenshots/app-library.webp" alt="Your Library with playlists and albums" width="24%">

### On Windows

<img src="docs/screenshots/desktop-home.webp" alt="The Windows app: the library at the side, Home in the middle and the player at the bottom" width="74%">

Music in these pictures: [credits](docs/screenshots/credits.json). The lyrics are made up. `npm run screenshots` takes the pictures again.

## Install

On Linux, or Windows with WSL 2:

```sh
curl -fsSLO https://raw.githubusercontent.com/mint-audio/mint/develop/run-local.sh
bash run-local.sh
```

It asks before it installs anything, builds Mint into `~/mint-server` in 10 to 30 minutes, and shows the address to open. A spare PC with 2 cores, 4 GB of memory and 20 GB of free disk is enough. You need no GitHub account, no domain and no account at a music service.

**→ [Install guide](docs/install.md)**, from nothing to the first song. [Self-hosting](docs/self-hosting.md) has HTTPS, storage, backups and everything else.

## Where the music comes from

Mint plays the files in your music folder. Plugins find more: each adds its songs to the search and its shelves to Home, and every song says where it came from and under which license. A new Mint has [**Free music**](https://github.com/mint-audio/mint-plugin-free-music). Add others from a web address or a folder, or write one. → [Plugins](docs/plugins.md)

## What you can do

- **Listen:** search everything at once, browse albums and stations, like songs and make playlists. Looking around never downloads anything; playing, liking or adding a song does.
- **Together:** [Jams](docs/jams.md) with a queue for everybody, [Blends](docs/blends.md) of two people's taste, and your year in [Wrapped](docs/wrapped.md).
- **Play with it:** [Mix](docs/mix.md) songs like a club DJ, sing along, or let the DJ choose. Singing along, Mix and the DJ are plugins that you [add](docs/self-hosting.md#features-to-turn-on).
- **Make it yours:** eight [themes](docs/themes.md), or your own colors, fonts and textures.
- **Bring your playlists** with [imports](docs/imports.md). Only the names of songs are copied, never their audio.
- **Ask:** an optional [assistant](docs/assistant.md) does things for you in your own words.
- **Run it:** invite people, see what is wrong under [Health](docs/health.md), and, if you have the rights to the music, [sell memberships](docs/billing.md).

## Build something

| You want | Read |
| --- | --- |
| To bring music from somewhere, or add a whole feature | [Writing a plugin](docs/writing-plugins.md). [Song Garden](https://github.com/mint-audio/mint-plugin-showcase) shows everything one can do |
| People to sign in to another app with their Mint account | [Sign in with Mint](docs/sign-in-with-mint.md) |
| A script, bot or dashboard that uses your music | [Developer API](docs/developer-api.md) |
| An AI agent that can play, queue and search | [MCP server](docs/mcp.md) |
| To change Mint itself | [Contributing](CONTRIBUTING.md) |

Rust on the server, React in the browser, Expo on phones and Windows. [All documentation](docs/README.md)

## Help

- [When something goes wrong](docs/troubleshooting.md) has the usual problems and what to do.
- Ask in [Discussions](https://github.com/mint-audio/mint/discussions), or [report a mistake](https://github.com/mint-audio/mint/issues/new/choose). [Getting help](SUPPORT.md) says what to send along.
- Found a security problem? [Tell us privately](SECURITY.md).

## License

[MIT](LICENSE). Parts by others are in [THIRD-PARTY.md](THIRD-PARTY.md). Music you play with Mint has its own license; please respect it.
