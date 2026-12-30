# Plugins next to Mint, version 2

A plugin of this kind is a program of its own on the same machine. Mint asks it over HTTP on
`127.0.0.1`. It can be written in any language. What it offers is in `does`:

- [`"catalog"`](#catalog-catalog): music from any source, with the same answers as a plugin on
  the web. This is the one to write for a new source. Any number run side by side.
- [`"feature"`](#feature-feature): a whole feature of Mint, with pages, cards and messages of its own.
  Any number, and a program can be a catalog too.
- [`"link"`](#link-link): hears what happens in Mint and does things in it for members, to connect it
  with other apps. Any number, alone or beside anything else.
- [`"music"`](#music-music), [`"download"` and `"video"`](#downloads-download-video): Mint's own
  catalog and downloads, by ids of 11 characters. The first plugin that does each is used.

This crate is the Rust side of both ends: `catalog`, `Music` and `Downloader` for Mint, `server`
for a plugin, and (feature `fake`) made-up plugins for tests. `catalog` also reads the answers of
plugins that only have a web address: see `docs/plugins.md`.

## Starting

Mint starts the program with

| Variable | |
| --- | --- |
| `MINT_PLUGIN_PORT` | the port to listen on, on `127.0.0.1` and nowhere else |
| `MINT_PLUGIN_TOKEN` | the secret Mint shows with every request |
| `MINT_COMMERCIAL` | `true` while this server sells memberships: leave out music that may not be used commercially |
| `MINT_HOME` | the folder its account file is in. On a server that is Mint's own, and only a `catalog` is told (one that is also a `feature` only if it has an `account`); on a volunteer's computer every plugin has one for itself |
| `MINT_PLUGIN_CACHE` | for a `catalog`, a `feature` and a `link`: a folder for what it can fetch again. It may be missing, and is deleted with the plugin |
| `MINT_PLUGIN_DATA` | for a `feature` and a `link`: a folder for its data, which is there, readable only by Mint's user, and saved with Mint's backups |
| `MINT_PLUGIN_PACKS` | for a `feature`: where Mint puts the large files of its `packs` |
| `MINT_PLUGIN_HOST` | for a `feature`: the Unix socket on which it may [ask Mint](../../docs/feature-plugins.md#114-asking-mint) |
| `FFMPEG_PATH` | for a `feature`: Mint's FFmpeg |

Port, token and settings are new with every start; a setting that changes means a restart.

Mint's server finds the running plugins in the JSON file named by `MINT_LOCAL_PLUGINS`, in an
order that stays the same. No file, or an empty one: no plugins.

```json
[{"id":"demo","name":"Demo","url":"http://127.0.0.1:4100","token":"…","does":["music","download","video"]}]
```

A feature and a link also have `"manifest"`, the path of the installed `plugin.json`. An update changes the
file, not the path; Mint reads it again whenever the plugin has started anew. A link has `"link"` as in that file.

## Requests

Every request carries

```
Authorization: Bearer <token>
x-mint-plugin-protocol: 2
```

Without the right token answer `401`, for another protocol `400`. Anything but `200` (and, in a
catalog, `404`) counts as a plugin that is out of order. So does no answer, a broken one, or one that makes no
sense: Mint then tries again later and never takes it for a song that does not exist. Say
so with an error (below) when that is what you mean.

When Mint closes the connection, nobody wants the answer any more: stop the work.

`GET /v2/about`

```json
{"id":"demo","name":"Demo","version":"1.0","protocol":2,"does":["music","download","video"],
 "troubles":[{"at":1765000000000,"message":"helper update failed: request timed out"}]}
```

`troubles` are recent problems that did not fail a request, oldest first. `at` is Unix time
in milliseconds, and no two are the same.

A plugin that starts programs of its own says how they are, for administrators:
`"services":[{"id":"painter","state":"running","since":1766000000000,"note":""}]`, where `state` is
`starting`, `running` or `stopped` and `id` is one from `feature.services` in `plugin.json`.

### Catalog (`"catalog"`)

The same files as [a plugin on the web](../../docs/writing-plugins.md), below `/v2/`, with the
two headers from above:

```
GET /v2/manifest.json
GET /v2/catalog/{type}/{id}.json         GET /v2/catalog/{type}/{id}/search=two%20words.json
GET /v2/meta/{type}/{id}.json
GET /v2/stream/song/{id}.json
GET /v2/lyrics/song/find/title=…&artist=….json
```

What differs:

- `id` in the manifest is the one in `plugin.json`. Mint recognizes the plugin by the latter.
- **Write your own addresses without the port**, as in `"poster": "covers/a1.jpg"` or
  `"url": "audio/s1"`: they lead to `/v2/covers/a1.jpg` and `/v2/audio/s1`. Mint keeps some for
  years, and the port changes. Every other address has to be a public `https` one, which Mint
  opens without your token. It follows no redirects from a plugin.
- `stream` may therefore name an `https` address, or one of your own when the source has none.

**Sending a song yourself.** Answer `GET /v2/audio/s1` (or whatever you named) with `200`, the type
as `content-type`, the size as `content-length` if you know it, and the bytes of one whole file, up
to 600 MiB. Mint reads it once, from the start, and keeps it; `range` is not used. Up to three songs
are asked for at the same time.

- Something has to arrive at least every minute, the beginning too. The whole may take 20 minutes.
- When something goes wrong on the way, break the connection. An answer that ends in an orderly way
  is a whole song.
- When Mint closes the connection, stop and throw away what you have.

**Say how good it is.** Songs in a list and streams can carry `quality` (codec, bitrate, size and so
on, see [the fields](../../docs/writing-plugins.md#catalogtypeidjson)). Mint compares it with other sources
before it fetches a song. Programs in Rust find the type in `mint_plugin::catalog::Quality`.

`404` says that there is no such album or song, and Mint does not ask for it again by itself. Use it
only when you are sure: while your source is out of reach, answer `502`. An answer may have 2 MiB and
take 15 seconds, a picture 8 MiB. Mint keeps answers for hours, so you need not; `"cacheMaxAge"` in
an answer says for how many seconds at most it may be kept (`0`: not at all). With the header
`x-mint-priority: background` nobody is waiting: let other requests go first.

Declare it in `plugin.json` with `"does": ["catalog"]` and `"runs_for": ["plugins"]`: it runs while
plugins are on in Mint's settings.

### Feature (`"feature"`)

What a feature adds is in its `plugin.json`, and what pages are made of is in
[Writing a plugin](../../docs/writing-plugins.md#a-plugin-that-is-a-feature). Mint asks with `POST` and
JSON, below `/v2/feature/`. Times are Unix milliseconds.

| Path | Question | Answer | Waits |
| --- | --- | --- | --- |
| `screen` | `{"page","item"?}` | a page | 8 s |
| `home` | `{}` | `{"card"}`, or `{"card":null}` | 2.5 s |
| `panel` | `{"song"}` | `{"blocks","colors"?}` | 4 s |
| `act` | `{"act","with","input","from","about"?,"press"}` | `{"say"?,"screen"?,"refresh"?,"close"?,"do"?}` | 15 s |
| `events` | `{"events"}`: up to 100, in order | `{"ok":true}` | 15 s |
| `tick` | `{"id","due","late"}` | `{"ok":true}` | 60 s |
| `news` | `{"epoch","after","wait"}` | `{"epoch","news"}` | `wait` and 10 s |
| `voice` | `{"song","want"}` | `{"state","file"?}`, [a copy with the singer apart](../../docs/feature-plugins.md#111-the-button-that-turns-the-singer-down) | 5 s |
| `give` | `{"work","question"}` | what [that work](../../docs/feature-plugins.md#115-work-for-another-plugin) says | 60 s |
| `call/…` | `{"method","path","query","body"}` | [anything of its own](../../docs/feature-plugins.md#113-calls-of-its-own) | 30 s |

`GET /v2/art/…` has its pictures: png, jpg or webp, at most 8 MiB.

Answer `200`; `404` when that page or thing isn't there any more; `422` with `{"error","field"?}` for the
person who asked, at most 200 letters. Anything else is a trouble on the plugin's card, and the person
reads that the plugin isn't answering. A question may have 64 KiB, an answer 512 KiB. Only a connection
that fails is tried again, for up to 3 seconds, so an `act` that arrived never arrives twice by Mint's doing.

The first four also have who asks and with which app, and all but `news` have the server's settings,
secrets included:

```
who       {"id":"m_8JcQv0…","name"?,"admin","settings":{…}}
server    {"speed":"usual","magic_word":"chlorophyll"}
app       {"ui":1,"look":"press","light":true,"wide":false}
song      {"id","title","artist","album"|null,"seconds"|null,"color"|null}
```

`who.id` is made by chance for each member and plugin and never Mint's own; `name` is there with
`"knows": ["names"]`. Settings are complete: what nobody set has its first value, and a secret that
nobody set is `null`. `color` is the strongest colour of the cover, if Mint has that at hand.

**`act`.** `from` is `{"place","page"?,"item"?}`, with `page`, `home`, `panel`, `menu` or `notice` as its
place. `input` is what was filled into a form, by field, or `{"on":true}` for a switch. An entry in a
menu sends its id as `act`, and `about` with `{"kind":"song","song"}` or
`{"kind":"album","title","songs"}`, only with songs this member can play. `press` is a UUID for each tap.

**`events`.** Each is `{"id","kind","at","who"}` and more:

| `kind` | | |
| --- | --- | --- |
| `played` | `song`, `listened` in seconds, `completed` | with `"hears": ["played"]`; never from a private session |
| `liked`, `unliked` | `song` | with `hears` |
| `settings` | `on` | a member changed theirs for this plugin, or turned it off (`"on":false`: keep what is theirs, and show it to nobody) or on again |
| `left` | `why`: `deleted` (the account) or `erased` (they asked for it); `who` has only the id | delete everything about them |

They come at least once, so remember the last 1,000 ids. What isn't answered with `200` is sent again,
after 10 seconds and then twice as long each time, up to an hour, or as soon as the plugin has started
again. What is older than a week, or more than 10,000, is dropped; `left` never is. Plays of a phone that was offline
come later, with their own time.

**`act`** answers with `do`, taps that happen by themselves. `{"page","instead":true}` there replaces the page
that was pressed on, for one that is gone.

**`tick`.** Work from `schedule`. After a time when Mint was off, what was missed comes once, with
`"late":true`. One that fails is tried three times, a minute apart.

**`news`.** Mint always holds one such question open. Answer as soon as there is something after `after`,
or with an empty list after `wait` seconds:

```json
{"epoch":"b1f0","news":[
  {"n":7,"to":"m_8JcQv0","changed":["garden","plant/p42","home","panel"]},
  {"n":8,"to":"everyone","changed":["neighbours"]},
  {"n":9,"to":"m_8JcQv0","notice":{"key":"bloom:p42","title":"Clair de Lune is in bloom","text":"It took five plays.","icon":"flower","page":"plant","item":"p42"}}]}
```

`epoch` is new with every start, `n` grows by one, and the last 500 are enough to keep. Asked with
another epoch than yours, answer at once, from the first. `to` is a member, `everyone` or `admins`;
open pages that are named in `changed` load again. `notice` needs `"may": ["notices"]` and one member. The
same `key` counts once for a member, forever, and a member gets at most 20 a day. `picture` can stand in
place of `icon`.

In Rust, `Server::feature` answers the questions and `Server::art` the pictures, `feature::Board` keeps the
news, and `Fake::feature` is a made-up one for tests.

### Link (`"link"`)

What it hears and does is in its `plugin.json`, as `"link": {"version":1,"hears":["song.*"],"acts":["player.pause"]}`.
Mint asks with `POST` and JSON, below `/v2/link/`: `hello`, `events`, `calls` (held until there is something to
do) and `done`. All Apothecary apps ask the same, so it is described once, in [`services/link-rs`](../link-rs/README.md),
which is also the Rust side of Mint for this part. The types are there too for a plugin in Rust. Every event and act
of Mint is in [docs/link-plugins.md](../../docs/link-plugins.md).

### Questions

All others are `POST` with a JSON body, and all but the two downloads answer with either

```json
{"ok": <result>}
{"error": {"code": "timeout"}}
```

of at most 16 MiB. An optional field without a value is `null` or left out.

### Music (`"music"`)

Below `/v2/music/`:

| Path | Question | Result |
| --- | --- | --- |
| `search_page` | `{"query","kind"}` | page |
| `search_more` | `{"token","kind"}`: the `continuation` of the page before | page |
| `search_mixed` | `{"query"}`: artists and albums, best first | page |
| `artist` | `{"browse_id"}` | artist |
| `artist_releases` | `{"browse_id"}`: everything, newest first | releases |
| `album` | `{"browse_id"}` | album |
| `playlist_page` | `{"browse_id"}` | `{"title"?,"items","continuation"?}` |
| `playlist_continuation` | `{"token"}` | the same |
| `playlist_songs` | `{"browse_id","limit"}`: up to 500 songs | `{"browse_id","title"?,"items","complete"}` |
| `credits` | `{"video_id"}` | `[{"role","names":[…]}]` |
| `lyrics` | `{"video_id"}` | `{"plain"?,"synced_lrc"?,"source"?}`, or `null` when there are none |

```
kind      "artist" | "album" | "song" | "video"
item      {"kind","id","title","artist"?,"album"?,"video_id"?,"music_video_type"?,"duration_seconds"?,
           "artist_ids":[…],"thumbnail_url"?,"year"?,"album_type"?,"explicit"}
page      {"items":[item],"has_more","continuation"?,"corrected"?}
artist    {"browse_id","name","items":[item],"radio_playlist_id"?,"thumbnail_url"?,"songs_browse_id"?}
releases  {"browse_id","name","items":[item],"complete"}
album     {"browse_id","title","artist"?,"artist_ids":[…],"year"?,"album_type"?,"thumbnail_url"?,"tracks":[track]}
track     {"position","video_id"?,"title","unavailable","music_video_type"?,"duration_seconds"?,
           "artist"?,"artist_ids":[…],"explicit"}
```

What the fields mean is written at the types in [`src/music.rs`](src/music.rs).

With the header `x-mint-priority: background` nobody is waiting for the answer. If you can
only ask your source so often, let requests without it go first.

Errors: `invalid_input` (with `field`), `transport`, `timeout`, `http` (with `status` and
perhaps `retry_after_seconds`), `response_too_large`, `invalid_response`.

### Downloads (`"download"`, `"video"`)

`POST /v2/download/resolve` with `{"video_id"}` looks up what a download would give, without
fetching it: `{"codec","content_length"?,"quality"?}`, the last as in a catalog. Without it Mint
goes by the codec and the size.

`POST /v2/download/audio` and `POST /v2/download/video` with `{"video_id"}` answer `200` at
once and then send frames:

```
1 byte   what it is
4 bytes  length of the rest, big endian, at most 1 MiB
…        the rest
```

| Byte | | |
| --- | --- | --- |
| 0 | still working | empty |
| 1 | progress | `{"downloaded","total"?}` in bytes |
| 2 | the next bytes of the audio, or of a video's picture | |
| 3 | the next bytes of a video's soundtrack | |
| 4 | done, the last frame | the result |
| 5 | failed, the last frame | the error, as in `{"code":"unavailable"}` |

Send something at least every ten seconds; after a minute of silence Mint gives up. Each
file may have at most 512 MiB.

The result repeats the sizes, so that Mint knows everything arrived. For audio it is
`{"bytes","container"?,"itag"?,"client"?,"strategy"?,"elapsed_ms"?}`, where `container` is
`"webm"` or `"mp4"` (Mint keeps nothing else) and `strategy` is `"native"` or `"ytdlp"`. For
a video it is `{"picture","soundtrack"}`.

Error codes that are about the song, which Mint does not retry: `unavailable`,
`age_restricted`, `unplayable`, `live`, `no_audio_format`, `too_large`, `invalid_video_id`,
`invalid_config` (with `field`). Those that pass: `bot_check`, `rate_limited`, `forbidden`,
`http` (with `status`), `transport`, `timeout`, `invalid_response`, `length_mismatch`, `io`,
`ytdlp_missing`, `ytdlp_failed`.

## Tests

`cargo test` needs nothing from outside: both ends talk over loopback.
