# Writing a plugin

A plugin can bring music from any source. It answers these addresses on the web, or as [a program on the server](#a-program-as-a-plugin). [`examples/plugins/free-music`](../examples/plugins/free-music/server.mjs) is a small one for the web that needs only Node 22. Give only what you have: everything but `manifest.json` is optional.

Every answer is JSON with status 200; `404` says that there is no such thing, and Mint doesn't try again. Mint keeps answers for hours, so you need not. An answer that changes sooner says so with `"cacheMaxAge"`: Mint keeps it for at most that many seconds after it read it, and `0` not at all, such as `{ "metas": […], "cacheMaxAge": 300 }`. It never makes Mint keep an answer longer than it would without it. Addresses are relative to the folder of `manifest.json`, so a key in the path (`https://music.example/KEY/manifest.json`) works for personal accounts. Members don’t see it, unless the plugin itself puts it into a `link` or into the address of a picture outside that folder. Parts of an address are percent-encoded.

### `manifest.json`

```json
{
  "id": "org.example.music",
  "version": "1.0.0",
  "name": "Example music",
  "description": "What it offers, in a sentence.",
  "logo": "logo.png",
  "resources": ["catalog", "meta", "stream", "lyrics"],
  "catalogs": [
    { "type": "album", "id": "new", "name": "New this week", "extra": [{ "name": "search" }, { "name": "skip" }] },
    { "type": "song", "id": "songs", "name": "Songs", "extra": [{ "name": "search", "isRequired": true }] }
  ]
}
```

`id` stays the same forever; Mint recognizes songs by it. `resources` names what you answer. Each of up to 12 `catalogs` becomes a shelf. `type` is `song`, `album`, `artist` or `playlist`. In `extra`:

- `search`: it is also asked for searches. Add `"isRequired": true` when it answers nothing else. Offer one for each type you can find, so that your music is in the normal search results. With `song` and `stream`, Mint can also use your songs for imported lists.
- `skip`: a search finds more than the first 30 entries.

### `catalog/{type}/{id}.json`

```json
{ "metas": [
  { "id": "a1", "type": "album", "name": "First album", "artist": "Ada", "year": 2026, "poster": "covers/a1.jpg" },
  { "id": "s1", "type": "song", "name": "One song", "artist": "Ada", "artistId": "ada", "album": "First album", "duration": 215, "explicit": false,
    "license": { "name": "CC BY 4.0", "url": "https://creativecommons.org/licenses/by/4.0/" },
    "link": "https://music.example/ada/one-song", "credit": "Ada, with Bo on the piano",
    "isrc": "USABC2400001",
    "quality": { "codec": "flac", "lossless": true, "sampleRate": 44100, "bitDepth": 16, "bitrate": 905, "bytes": 24320000 } }
] }
```

Up to 30 entries, the best first. Only `id` (up to 500 bytes; letters outside English take 2 to 4) and `name` are required, but an import takes a song only if its full title, `artist` and `duration` (in seconds) fit. `artistId` opens the artist's page. Leave `duration` out where you don't know it.

`license`, `link` (its page at the source) and `credit` (whom to name, if the artist isn't enough) are shown with the song, also after somebody added it. Give them for everything whose license asks for it.

`explicit` is `true` for the explicit version of a song, `false` for one that your source says is clean, and left out when you don't know. Don't write `false` because nothing says otherwise: a member who hears only clean songs could then get the explicit one.

`isrc` is the recording's international number. With it Mint recognizes the same song at another source. A song that has to stay clean (one of the catalog without the explicit mark, or one that a member who hears only clean songs has) never comes from a copy marked explicit. One that says nothing about it may stand in only with the same `isrc`, or for a song of the catalog when the catalog has no explicit version of that title and artist: the explicit version has the same name and length.

`quality` says what the file is like, so that Mint can compare sources before it downloads anything:

| | |
|---|---|
| `codec` | `flac`, `alac`, `pcm` (WAV and AIFF), `mp3`, `aac`, `opus`, `vorbis` |
| `lossless` | Whether nothing was left out when it was made. Only needed for other codecs. |
| `sampleRate` | In Hz, such as `44100` |
| `bitDepth` | Such as `16` or `24`, for lossless files |
| `bitrate` | The average in kbit/s, such as `320` |
| `bytes` | The size of the file |

Leave out what you don't know, and don't guess: Mint looks at the file after the download, and a source that promises more than it sends is believed less. Without `quality` Mint goes by what your songs were like before. A song's **Versions** show your plugin with the quality its files have proven, not what it says. A file in a lossless format that was made from a compressed one counts as a broken promise, also when you don't say. More than CD quality counts as CD quality here, as no file can show it apart from a CD made larger.

A search asks `catalog/{type}/{id}/search=two%20words.json`, and with `skip`, for what follows the first 30 entries, `…/search=two%20words&skip=30.json`, up to about 1,000. Without entries in the answer that was all. A shelf shows its first 30 entries and nothing more; it can list playlists or albums to hold more songs.

### `meta/{type}/{id}.json`

An album or playlist with its songs, in order, up to 500. Songs take the artist, album and cover from it unless they name their own, and from an album also the license, link and credit.

```json
{ "meta": { "id": "a1", "name": "First album", "artist": "Ada", "songs": [{ "id": "s1", "name": "One song", "duration": 215 }] } }
```

An artist has their best songs and their albums, newest first, up to 500 each:

```json
{ "meta": { "id": "ada", "name": "Ada", "poster": "ada.jpg", "description": "Plays the piano.", "songs": [{ "id": "s1", "name": "One song" }], "albums": [{ "id": "a1", "name": "First album", "year": 2026 }] } }
```

### `stream/song/{id}.json`

```json
{ "streams": [{ "url": "https://files.example/s1.flac", "quality": { "codec": "flac", "bitrate": 905, "bytes": 24320000 } }] }
```

`quality` is the same as [in a list](#catalogtypeidjson), and counts more than what is there.

Mint takes the first address and downloads it at once, so it may expire after a few minutes. MP3, AAC or ALAC in M4A, FLAC, Ogg Opus or Vorbis, WAV and AIFF work, up to 600 MB and two hours. Send `Content-Length` if you can: without it, Mint takes a file that is over 10 seconds and a fifth shorter than `duration` for a broken download.

### `lyrics/song/find/title=…&artist=…&album=…&duration=….json`

Asked for any song, when Mint's own sources have no timed lyrics for it. `synced` is LRC text.

```json
{ "lyrics": { "synced": "[00:12.00]First line", "plain": "First line", "source": "Example" } }
```

### Describing music, or having the files

Mint [links](plugins.md#when-one-plugin-describes-anothers-music) the songs of a plugin that has files to those of one that describes music. Nothing extra is needed for that, but what you send decides how much Mint can link.

**A plugin with files** (it answers `stream`):

- `duration` and `artist` on every song. Without them a song is never linked.
- An album shelf (`type` `album`, not only for searches, with `skip`) that lists all your albums, newest first. Mint goes through it in the background, one album at a time, and asks for each album's `meta` like a listener does, so a program next to Mint that reads tags only for somebody waiting reads them then. It opens at most 20 albums a round whose files have no length yet, and reads a shelf 5,000 albums at a time, going on from there next round. Files that still have no length after a day stay unlinked, and the rest of their album is matched.
- In `meta/album/…`, the songs in their order on the album, the discs one after another. That order is how Mint recognizes an album, also without track numbers.
- `isrc` and `explicit` where the file says, and leave them out where it doesn't.
- `"soundtrack": true` on an album that is the music of a film, a series or a game. Mint then links it only to an album that is a soundtrack too, by what the describing plugin says or by its name (`Soundtrack`, `Score`, `OST`). Where that plugin says nothing about it, Mint links the album only when nearly all songs fit on both sides, and otherwise leaves it to an administrator.
- `artistId`, so that Mint can link your artists too.
- `"describe": true` in the manifest if Mint's catalog should describe your music, such as when your names come from file and folder names. Without it, Mint's catalog describes a plugin only when many of its albums or songs have no `artist` or `poster`; `"describe": false` says never. An administrator can always choose otherwise.

**A plugin that describes music** answers `meta`, not `stream`, and has `catalogs` with `search` for both `album` and `song`. An administrator can then choose it in **Linked music**. For each album that it looks at, Mint searches your albums for its artist and name and opens up to three of them; a small one of three songs or less also gets a song search for each song.

- In `meta/album/…`, every song with `duration`, `artist` and `artistId`, in order, and `explicit` set to `true` or `false` wherever you know it: a song that is marked neither may be either version.
- `soundtrack` set to `true` or `false` on albums wherever you know it.
- Song search results with their `album`.
- `meta/artist/…` for artist pages, and `poster` for covers.

Mint asks a describing plugin at most once every six seconds and 600 times a day (a program next to Mint is told that nobody waits for these answers), keeps what it answers like any other answer, and waits a while after errors. Your ids show in the apps, so keep them the same.

## What Mint does and doesn't do

- Lists are kept for three hours or longer, unless they say otherwise with `"cacheMaxAge"`, and shown from Mint’s copy while they refresh. Pictures go through Mint, so a listener's device never contacts the plugin.
- A plugin learns which searches, albums and songs are asked for, never by whom, unless it is [a feature](#a-plugin-that-is-a-feature), which Mint says before installing.
- Mint opens only public `https` addresses for a plugin. One that runs on your own network can be added too, and Mint then reaches that one address there, nothing else.
- An entry that doesn't make sense is left out; the others still show. If that leaves nothing of a list, the plugin's card in the admin portal says so. A search waits about 2.5 seconds for a plugin when another one has found something, and otherwise 8; a late answer is there for the next search. Answers may be 2 MB and take 15 seconds.

The code is in `services/plugin-rs/src/catalog.rs`, which reads the answers, and `services/api-rs/src/plugins`: `web.rs` asks, `songs.rs` saves songs.

## A program as a plugin

A plugin can be a program next to Mint instead of a web service. Mint talks to it over `127.0.0.1` with a secret that changes whenever both start again. It can be written in any language and gives the same answers as above, but can also send a song itself, for sources that have no plain address. [`services/plugin-rs`](../services/plugin-rs/README.md) has the details, and those of the programs that look music up for Mint's own catalog (`music`, `download` and `video`).

To try one out, [make a source](#making-a-source) in a folder, then `mint source add` that folder.

### Making a source

Write [`plugin.json`](#pluginjson) and a program that answers [Mint's questions](../services/plugin-rs/README.md), then let Mint fill a folder:

```sh
mint source build ~/my-source --plugin ~/code/demo --name "Ada's plugins"
```

`--plugin` can be given several times. If `plugin.json` has `build` and its Cargo manifest is there, the program is compiled; otherwise it is taken from `bin/` in the plugin's folder. It can be a script with `#!` in its first line, if every server has what runs it. Run the command again for each new version, with a higher `version` in `plugin.json`. The newest three versions of each plugin stay.

A package is for one kind of computer. Compiling makes the one for yours. To offer others, put programs that are ready in these folders; one that is there is used instead of compiling:

| | |
| --- | --- |
| `bin/linux-x86_64/demo`, `bin/linux-aarch64/demo` | for servers, and volunteers with Linux |
| `bin/windows-x86_64/demo.exe` | for volunteers with Windows |
| `bin/macos-x86_64/demo`, `bin/macos-aarch64/demo` | for volunteers with a Mac |

Mint looks whether each really is for that kind. Scripts can't be offered for Windows. Or run the command on each kind, with the same folder and key: what is there for the other kinds stays.

Put the folder on any web server with `https`, as it is:

```
mint-source.json
mint-source.json.sig
demo/demo-1.2.0-linux-x86_64.mintplugin
```

Upload the packages first and the two `mint-source` files last. While those two don't fit together, servers only say so and try again later.

To share it with a few people, put it in a folder with a long random name (`https://example.org/Jq7xW2…/`), or let the web server ask for a name and password. Addresses with a `?` don't work. Letters such as `@`, `:` and `/` in a password are written as `%40`, `%3A` and `%2F`.

**Keep the key.** The first build makes it: `~/.config/mint/plugin-source.key`, or the file that `MINT_PLUGIN_KEY` names. Whoever has it can give programs to everybody who added your source, so don't upload it with the folder, and keep a copy somewhere private. Without it there are no more updates: people would have to remove your source, add the new one and install a newer version from there. Tell them the key that `mint source build` prints, so they can compare it.

Nobody needs Mint to make a source. With OpenSSL and `zip`:

```sh
openssl genpkey -algorithm ed25519 -out key.pem                                     # once; keep it private
openssl pkey -in key.pem -pubout -outform DER | tail -c 32 | base64                 # "key" in the list
(cd ~/code/demo && zip - plugin.json bin/demo) > demo/demo-1.2.0-linux-x86_64.mintplugin
wc -c demo/*.mintplugin; sha256sum demo/*.mintplugin                                # "bytes" and "sha256"
openssl pkeyutl -sign -rawin -inkey key.pem -in mint-source.json | base64 > mint-source.json.sig
```

`mint-source.json` looks like this:

```json
{
  "format": 1,
  "name": "Ada's plugins",
  "description": "What is here, in a sentence.",
  "key": "qk1m…=",
  "serial": 1797500000,
  "plugins": [{
    "id": "demo",
    "name": "Demo",
    "description": "What it does, in a sentence.",
    "maker": "Ada",
    "icon": "demo/icon.png",
    "does": ["catalog"],
    "runs_for": ["plugins"],
    "protocol": 2,
    "versions": [{
      "version": "1.2.0",
      "packages": {
        "linux-x86_64": { "file": "demo/demo-1.2.0-linux-x86_64.mintplugin", "bytes": 1834211, "sha256": "9f2c…" }
      }
    }]
  }]
}
```

| | |
| --- | --- |
| `key` | the maker's public ed25519 key (32 bytes), in base64 |
| `name` | up to 80 letters, and not just a number |
| `serial` | must grow with every change. `mint source build` uses the time |
| `version` | numbers and dots only, the same as in the package's `plugin.json` |
| `packages` | one for each kind of computer: `linux-x86_64`, `linux-aarch64`, `windows-x86_64`, `macos-x86_64`, `macos-aarch64` |
| `mint-source.json.sig` | the ed25519 signature over exactly the bytes of `mint-source.json`, in base64 |
| `.mintplugin` | a zip with exactly two files: `plugin.json` and `bin/<program>`, for Windows `bin/<program>.exe` |

`description` and `icon` can be left out. A list may be 2 MB, a package 256 MB and a program 512 MB.

### `plugin.json`

```json
{
  "id": "demo",
  "name": "Demo",
  "version": "1.2.0",
  "maker": "Ada",
  "description": "What it offers, in a sentence.",
  "protocol": 2,
  "does": ["catalog"],
  "runs_for": ["plugins"],
  "build": { "manifest": "Cargo.toml", "binary": "demo" }
}
```

| Field | |
| --- | --- |
| `id` | the name of the service and its log, and what Mint recognizes its songs by: small letters, digits and `-` |
| `version` | numbers and dots, such as `1.2.0` |
| `maker`, `description` | people see them before they install the plugin |
| `icon` | optional: a png, jpg, svg or webp next to `plugin.json` |
| `does` | what Mint asks it for: `catalog` for music from any source, as described [above](#writing-a-plugin), `feature` for [pages and more](#a-plugin-that-is-a-feature), `import` for [bringing music over](#bringing-music-over), `link` for [connecting Mint with other apps](#connecting-mint-with-other-apps); a plugin can do several. Of `music`, `download` and `video` only the first plugin that does it is used, by `id` |
| `runs_for` | it runs while any of these is on: `plugins` for a `catalog`, a `feature` or a `link`, `imports`, or `music_search` in the catalog |
| `build` | the Cargo manifest, from the plugin's folder, and the program it makes |
| `program` | without `build`: the name of the program in `bin/` |
| `feature` | for a `feature`: [what it adds to Mint](#feature-in-pluginjson) |
| `import` | for an `import`: [the links it reads and where people sign in](#bringing-music-over) |
| `link` | for a `link`: [what it hears and does](link-plugins.md#pluginjson) |
| `account` | optional: somebody can sign in with the program. `file` is there while they are, from the folder in `MINT_HOME`. `label` is the account's name, and `about` says in a sentence or two why to sign in and who then sees what. With `"optional": true` the plugin works without it too |

The launcher starts the program with `serve`, the address and secret in its environment, `MINT_COMMERCIAL=true` while the server sells memberships, for a `catalog` also `MINT_HOME` and a folder for what it can fetch again (`MINT_PLUGIN_CACHE`, deleted with the plugin), for a `feature` and a `link` [a folder for its data](#its-data), and Mint's settings for downloads, but none of Mint's keys or passwords (`SETTINGS` in `services/mint-launcher/src/plugins.rs`). For an account it runs `account login`, `logout`, `status` or `expired`; the last one has five seconds and ends with 3 when somebody has to sign in again. These have `MINT_HOME` and `MINT_PLUGIN_CACHE` too. On a volunteer's computer `MINT_HOME` is a folder of the plugin's own.

## Bringing music over

A plugin with `"does": ["import"]` and `"runs_for": ["imports"]` reads playlists from another service for **Settings → Music imports**. Mint does the rest: it finds the songs, makes the playlists and lists what is missing. `plugin.json` says what it reads:

```json
"import": {
  "hosts": ["music.example.com"],
  "schemes": ["example"],
  "example": "https://music.example.com/playlist/…",
  "account": { "host": "accounts.example.com", "needs": ["client_id", "client_secret"] }
}
```

`hosts` are exact names of websites, and `schemes` are for addresses such as `example:playlist:1`. Mint only hands the plugin links to these. `account` is for services where people sign in: `host` is the only website Mint sends them to, and `needs` names [server settings](#fields) that have to be filled in first, so such a plugin is also a [feature](#a-plugin-that-is-a-feature). The `help` of a setting can have `{callback}`, which Mint replaces with the address the service has to send people back to.

Mint asks with `POST` and JSON. `server` in every question has the plugin's server settings.

| Address | Question | Answer |
| --- | --- | --- |
| `/v2/import/link` | `link` | `key`, `title`, `songs`, `note` |
| `/v2/import/sign-in` | `callback`, `state` | `url`, `keep` |
| `/v2/import/signed-in` | `callback`, `code`, `keep` | `token` |
| `/v2/import/lists` | `token`, `after` | `lists` of `{kind, id, title, owner, artists, total}`, `next`, `warning` |
| `/v2/import/songs` | `token`, `kind`, `id`, `after` | `songs`, `next` |

- A song is `{title, artists, album, durationMs, isrc, unavailable}`. Only `title` is required. `unavailable` says why this one can't come over.
- `key` names the list for good, so bringing it over again adds to the same playlist. `kind` is `liked`, `album` or `playlist`.
- The plugin keeps nothing about people. Mint stores `keep` and `token` encrypted, hands them back, and forgets the token when the lists are read. `next` comes back as `after`.
- When something can't be read, answer with status 422 and `{"error": "a sentence for people", "why": "missing"}`. `why` is `missing`, `denied`, `expired`, `rate_limited` or `unavailable`.

In Rust, `Server::imports` in [`services/plugin-rs`](../services/plugin-rs/README.md) takes the answers.

## Connecting Mint with other apps

A plugin with `"does": ["link"]` hears what happens in Mint and does things in it for members. All Apothecary apps have this part alike, so one program can be a plugin of several of them: when a meeting begins in one, the music stops in the other.

```json
"does": ["link"],
"runs_for": ["plugins"],
"link": { "version": 1, "hears": ["playlist.created", "release.*"], "acts": ["player.pause", "player.resume"] }
```

Mint opens all connections: it says hello, tells what happened, asks what there is to do and says how it ended, each with a `POST` below `/v2/link/`. The [guide](link-plugins.md) has every event and act and the rules for who somebody is; what the two say to each other is in [`services/link-rs`](../services/link-rs/README.md). Only programs on the server can do this, not plugins on the web.

## A plugin that is a feature

Such a plugin adds pages, a card on Home, a tab in now playing, entries in song menus and messages. It sends no HTML and no code: it answers with blocks such as a list of cards, and Mint draws them with its own parts, so they fit every theme on the web, on phones and on Windows. It is always [a program on the server](#a-program-as-a-plugin). Mint asks it, over the same address and with the same secret as everything else. [`services/plugin-rs`](../services/plugin-rs/README.md#feature-feature) has every question and answer, and for Rust the types and a server.

### A small one, complete

A page that counts how often each member has pressed a button, and the songs they have played. `plugin.json`:

```json
{
  "id": "counter",
  "name": "Counter",
  "version": "1.0.0",
  "maker": "Ada",
  "description": "Counts things.",
  "protocol": 2,
  "does": ["feature"],
  "runs_for": ["plugins"],
  "program": "counter",
  "feature": {
    "contract": 1,
    "icon": "chart",
    "colors": ["#1f6f8f", "#2aa6a0"],
    "pages": [{ "id": "count", "name": "Counter", "icon": "chart", "menu": true }],
    "settings": { "member": [{ "id": "step", "kind": "slider", "label": "Count in steps of", "min": 1, "max": 10, "step": 1, "default": 1 }] },
    "hears": ["played"]
  }
}
```

`bin/counter`, which needs only Node 22 on the server:

```js
#!/usr/bin/env node
import { createServer } from "node:http";
import { readFileSync, renameSync, writeFileSync } from "node:fs";

const { MINT_PLUGIN_PORT: port, MINT_PLUGIN_TOKEN: token, MINT_PLUGIN_DATA: folder } = process.env;
const file = `${folder}/counts.json`, epoch = String(Date.now());
let members = {}, news = [], waiting = [];
try { members = JSON.parse(readFileSync(file, "utf8")); } catch { /* the first start */ }

const of = (id) => members[id] ??= { pressed: 0, played: 0, seen: [] };
/** Complete at every moment, so that a backup never gets half a file. */
const save = () => { writeFileSync(`${file}.new`, JSON.stringify(members)); renameSync(`${file}.new`, file); };
/** Open pages of this member load again. */
const changed = (to) => {
  news = [...news, { n: (news.at(-1)?.n ?? 0) + 1, to, changed: ["count"] }].slice(-500);
  for (const wake of waiting.splice(0)) wake();
};

const answers = {
  screen: ({ who }) => ({ title: "Counter", blocks: [
    { kind: "stats", stats: [{ value: String(of(who.id).pressed), label: "pressed" }, { value: String(of(who.id).played), label: "songs played" }] },
    { kind: "buttons", buttons: [{ label: "Count", icon: "plus", tone: "main", tap: { act: "count" } }] },
  ] }),
  act: ({ act, who }) => {
    if (act !== "count") return null;
    of(who.id).pressed += who.settings.step;
    save();
    return { refresh: true };
  },
  events: ({ events }) => {
    for (const { id, kind, who } of events) {
      if (kind === "left") delete members[who.id];
      else if (kind === "played" && !of(who.id).seen.includes(id)) {
        const member = of(who.id);
        member.played++;
        member.seen = [...member.seen, id].slice(-1000); // the same event can come twice
        changed(who.id);
      }
    }
    save();
    return { ok: true };
  },
  news: async ({ epoch: known, after, wait }) => {
    const newer = () => known === epoch ? news.filter(({ n }) => n > after) : news;
    if (known === epoch && !newer().length) await new Promise((wake) => { waiting.push(wake); setTimeout(wake, wait * 1000); });
    return { epoch, news: newer() };
  },
};

createServer(async (request, response) => {
  const say = (status, body) => response.writeHead(status, { "content-type": "application/json" }).end(JSON.stringify(body));
  if (request.headers.authorization !== `Bearer ${token}`) return say(401, {});
  if (request.headers["x-mint-plugin-protocol"] !== "2") return say(400, {});
  if (request.url === "/v2/about") return say(200, { id: "counter", name: "Counter", version: "1.0.0", protocol: 2, does: ["feature"], troubles: [] });
  const answer = answers[request.url.replace("/v2/feature/", "")];
  if (!answer) return say(404, {});
  let body = "";
  for await (const part of request) body += part;
  const said = await answer(JSON.parse(body));
  say(said ? 200 : 404, said ?? {});
}).listen(Number(port), "127.0.0.1");
```

Then `mint source build ~/my-source --plugin ~/code/counter`, `mint source add ~/my-source` and `mint plugins install counter`.

### `feature` in `plugin.json`

| Field | |
| --- | --- |
| `contract` | `1`. A Mint that is older than the number leaves the feature out and says why; music of the same plugin still works |
| `icon`, `colors` | one of [Mint’s icons](#icons), also for pages, entries and the tab that name none; and two colours like `"#1f8f5f"` for the light behind its pages |
| `pages` | 1 to 12: `id`, `name`, `icon`; with `"menu": true` (at most 2) it has a place in the menu; `"for": "admins"` hides it from everybody else |
| `home` | `true` for a card on Home |
| `panel` | `name` and `icon` of its tab beside the lyrics and the queue |
| `artist` | `true` for a part of artists’ pages, above the related artists. Mint asks `artist` with `{"artist": {"name"}}`, and your answer is `blocks`, or an empty list to take no room. Needs Mint 3.10 |
| `companion` | `true` for a small creature beside the player. Mint asks `companion`, and your answer has its name and how it looks in letters ([all of it](feature-plugins.md#124-places)). Needs Mint 3.12. Since Mint 3.16 it can listen along, walk, act by itself and be picked up |
| `actions` | up to 4 entries in menus: `id`, `name`, `icon`, and `on` with `song`, `album` or both |
| `settings` | `member` and `server`, up to 20 [fields](#fields) each, with the first value as `default`. Only `server` can have a `secret` |
| `hears` | `played`, `liked`, `unliked`: Mint tells it when members do that |
| `knows` | `names`: it gets members' names |
| `may` | `notices`: send members messages; `playlists`: offer a playlist to save |
| `schedule` | up to 8 works: `id`, `name`, and either `minutes` (5 to 1440) or `at` (`"04:00"`, the server's time), with `"on": "sunday"` for once a week |
| `services` | up to 4 programs it starts itself, for administrators to see: `id`, `name`, `about` |
| `player`, `perks`, `packs`, `gives`, `needs`, and `songs` and `server` in `may` | for [larger features](#larger-features) |

An `id` is 1 to 40 of `a-z`, `0-9`, `_` and `-`, a name 1 to 40 letters, the whole object 16 KB. `mint source build` refuses what breaks a rule. Mint turns the object into the sentences people read before they install the plugin, and signs them with the list. **A version that asks for more than the one before waits until somebody installs it by hand**, so ask for what you need from the start, and for nothing else.

### Blocks

A page is `{"title", "blocks": [ … ]}`, and can have `colors` or `tint` (a picture) for the light behind it, `more` (up to 6 buttons behind ⋯) and `refresh` (load again after so many seconds, at least 30). A card on Home is one card, the tab in now playing only `blocks`.

| `kind` | Fields |
| --- | --- |
| `hero` | `title`, `kicker`, `text`, `picture`, `round`, `buttons` (3) |
| `heading` | `title`, `text`, `button` |
| `text` | `text`, with `**bold**`, lists and links |
| `notice` | `text`, `tone`, `title`, `icon`, `button` |
| `scene` | `picture`, `ratio` (width by height, 0.5 to 3), `alt`, and `spots` (24) that can be pressed: `x`, `y`, `w`, `h` from 0 to 1, `label`, `tap` |
| `cards` | `as` (`shelf`, `grid` or `feature`), `title`, `text`, `cards` (60): `title`, `text`, `kicker`, `picture`, `icon`, `colors`, `round`, `badge`, `tap`, `play` |
| `rows` | `title`, `rows` (100): `title`, `text`, `icon`, `picture`, `value`, `badge`, `tone`, `tap`, `switch` (`{"on", "act", "with"}`), `menu` (6 buttons) |
| `songs` | `title`, `numbered`, `songs` (200) |
| `stats` | `stats` (2 to 6): `value`, `label`, `icon`, `tone` |
| `progress` | `label`, `text`, `tone`, and `value` from 0 to 1, or `live` (`{"from", "to"}`): the bar then moves with the song that plays |
| `bars` | `title`, `text`, `bars` (31): `label`, `value`, `text` |
| `tabs` | `tabs` (2 to 5): `name`, `page`, `item` |
| `buttons` | `buttons` (4) |
| `form` | `fields` (12), `button` (its text), `act`, `with` |
| `empty` | `icon`, `title`, `text`, `button` |

A button is `label`, `icon`, `tone` (`main`, `plain`, `danger`) and `tap`. Other tones are `plain`, `accent`, `good`, `warn` and `danger`. Give any block an `alt`: a Mint that doesn't know its kind shows that text.

**Pictures** are your own, by an address such as `"art/bed/3f9c.png"`: Mint asks `GET /v2/art/bed/3f9c.png` for it and keeps it for a month, so one that changes needs a new name. Letters, digits, `-`, `_` and `.`, ending in `.png`, `.jpg` or `.webp`, at most 8 MB. Themes redraw them, for example in pixels, and a wide one keeps its shape. Whoever gets such an address can open the picture, as with covers.

**Songs** are `{"song": "<id>"}` with an id you got from Mint, or, for a plugin that is also a `catalog`, `{"own": { … }}` with an entry just as in [a list](#catalogtypeidjson); both can have a `note`.

**A tap** has one of these:

| | |
| --- | --- |
| `{"page": "plant", "item": "p42"}` | opens a page of yours. `item` is up to you: up to 100 letters, digits, `_` and `-` |
| `{"open": "home"}` | a page of Mint: `home`, `search`, `library`, `liked`, `settings` |
| `{"own": { … }}` | the page of an album, artist or playlist of your catalog |
| `{"web": "https://…"}` | leaves Mint, after asking |
| `{"play": [songs], "at": 0}`, `{"queue": [songs]}` | plays or queues songs |
| `{"playlist": {"name": "…", "songs": ["<id>"]}}` | saves a playlist for the member, with `may: playlists` |
| `{"copy": "text"}`, `{"link": "plant", "item": "p42"}` | copies a text, or the web address of a page of yours |
| `{"sheet": {"title", "blocks"}}` | opens a small window |
| `{"act": "water", "with": { … }, "ask": {"title", "text", "yes", "danger"}}` | asks first if you say so, then asks you (`/v2/feature/act`) |

An `act` that begins with `admin.` comes only from administrators; Mint makes sure of that. **Check everything else yourself**, above all whether what `with` names belongs to the member who asks. What you answer is `{"say", "refresh", "close", "screen", "do"}`, all optional: a short message, load the page again, close the window, show another page, or up to 3 taps that happen by themselves. There, `{"page": "list", "instead": true}` replaces the page that was pressed on, for one that you just deleted. To say that something was filled in wrong, answer `422` with `{"error": "…", "field": "name"}`.

Mint leaves out what it doesn't know, what a member may not do and songs a member can't play, together with the button or row around it, and cuts an answer at 60 blocks and 300 entries.

### Fields

For settings and forms: `id`, `kind`, `label`, `help`, `needed`, and `value` (in `plugin.json`: `default`).

| `kind` | |
| --- | --- |
| `switch` | on or off |
| `choice` | `options`: 2 to 12 of `{"value", "label"}` |
| `text` | `max` (200, at most 2000), `long` for several lines, `placeholder` |
| `number`, `slider` | `min`, `max`, `step` |
| `time` | such as `"07:30"` |
| `secret` | Mint keeps it encrypted and never shows it again |

Mint checks every value before you get it. After Mint itself was restarted it doesn't know forms that were open until then, so check what must never be wrong.

### Icons

`sprout flower leaf tree sun moon cloud rain snow wind drop flame star heart sparkles trophy medal gift calendar clock bell music disc headphones mic singer radio list play shuffle people person home map compass camera picture book pencil trash plus check settings shield lock eye download upload refresh search chart bolt game puzzle`

### Its data

`MINT_PLUGIN_DATA` is a folder that only your program uses. It stays through updates and after the plugin is removed, for when it is installed again from the same source, and is part of every backup, up to 1 GB. So that a copy is never broken, either keep every file complete at any moment (write a new one, then rename it), or keep finished copies in `backup/`: if that folder exists, Mint saves only what is in there, and restores it straight into the data folder. A database such as SQLite needs the second way.

An update that doesn't start is undone, so a new version may change data only in a way that the version before can still read.

**When a member turns you off** (`settings` in the events, with `"on": false`), show nothing of theirs to others until it is `true` again, but keep it.

**When a member leaves** (`left` in the events), delete everything about them. Mint sends it again until you answer `200`.

**More programs** of your own are yours to start, to restart and to stop; they end together with yours. Say in `/v2/about` how they are, and administrators see it.

### Larger features

Most plugins don't need any of this. [Feature plugins, section 11](feature-plugins.md#11-larger-features) has the details.

- **A button that turns the singer down.** `player.voice` puts it under the lyrics. Mint's players have the slider and the sound; you can give them a copy of the song with the singer apart.
- **Calls of your own.** Apps ask `/api/features/<id>/call/<path>`, and you get it at `/v2/feature/call/<path>` with the member who asked. Answer with JSON, or name a file of yours in the header `x-mint-file` and Mint sends it.
- **Asking Mint.** On the Unix socket in `MINT_PLUGIN_HOST` you can ask for a song's file and how much room is left, and with `"may": ["library"]` what a member likes, plays and has in playlists. [The questions](feature-plugins.md#114-asking-mint).
- **Large files.** A model of 2 GB doesn't belong into a plugin. List it in `packs` with its address, size and SHA-256. Administrators see the size and press **Download**; you find it in `MINT_PLUGIN_PACKS`.
- **Something a plan can leave out.** `perks` gives it a name on the plans of servers that sell memberships.
- **Somebody who hosts the music.** `player.host` lets you choose what plays next, with a word before it. Mint's players do the playing and the speaking, also behind a locked screen. [Section 13](feature-plugins.md#13-somebody-who-hosts-the-music).
- **Work for another plugin.** Say what you can do in `gives`, and whom you can't do without in `needs`.

#### A page of your own code

If the blocks aren't enough, draw a page yourself. Put it into the folder `web` beside `plugin.json`, and name it: `"pages": [{ "id": "board", "name": "Board", "menu": true, "app": "index.html" }]`.

```html
<!doctype html>
<meta charset="utf-8">
<script type="module" src="board.js"></script>
<main id="board"></main>
```

Copy `packages/client/src/plugin-kit.ts` from Mint's repository into your plugin, and bundle it with your script:

```ts
import { openMint } from "./plugin-kit";

const board = document.getElementById("board")!;
const mint = await openMint({ go: ({ item }) => show(item) });

async function show(item?: string) {
  const { text } = await mint.call<{ text: string }>(`board/${item ?? "first"}`);
  board.textContent = text;
  mint.ready();
}
```

`mint.call` asks your program, at `/v2/feature/call/board/first`. Call `ready` once something is there to see; until then Mint shows that the page is loading.

- The page runs in a sealed frame. It has no cookies and no storage, and can't reach the internet: put every script, font and picture into `web`, and ask your own program for the rest. Scripts inside the HTML don't run. `mint.keep` remembers small things on the device.
- It wears Mint's stylesheet and theme. Use `var(--color-bg)`, `var(--color-fg)`, `var(--color-mint)` and their like, so that it looks right in every theme.
- The frame is as large as the window. Place your content with `--app-top`, `--app-left`, `--app-width` and `--app-height`.
- If you play sound, say so with `mint.playing`, and say it again when it starts, stops or jumps. Mint then pauses its own player and shows your sound in its place. Give `file`, the same sound as one file, or it stops when a phone is locked.
- An entry in `actions` with `"opens": "board"` brings people there with what they tapped, which your `tap` gets.

[Section 12](feature-plugins.md#12-pages-of-a-plugins-own) has all of it.

For something that takes long, answer at once with how far it is, and let the app ask again. Do one heavy thing at a time, at low priority: music has to go on playing.
