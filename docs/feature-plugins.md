# Feature plugins

A plugin can be a whole feature of Mint: its own pages, a card on Home, a tab in now playing, entries in menus, settings, messages, work at set times, programs of its own and data of its own, on the web, phones and Windows. This is the full contract, with the reasons behind it. To write a plugin, start with [Writing a plugin](writing-plugins.md#a-plugin-that-is-a-feature). The showcase plugin, [**Song Garden**](https://github.com/mint-audio/mint-plugin-showcase), uses every part of sections 2 to 8. [Section 11](#11-larger-features) is for features that need more: a button in the player, calls of their own, large files and work for another plugin. Karaoke, which used to be part of Mint, uses those. What a plugin hears of members and does for them so that other apps can join in is not part of this contract: that is [`link`](link-plugins.md), which can stand beside `feature`.

## 1. Decisions

| Question | Answer | Why |
| --- | --- | --- |
| How is it marked? | `"does": ["feature"]` and one object `feature` in `plugin.json`. `protocol` stays 2, `runs_for` stays `["plugins"]` | Older Mints ignore new words and fields, but refuse a new protocol or a new `runs_for` |
| Who opens connections? | Always Mint. News from the plugin comes back in a held question | In the plugin checker's box, `127.0.0.1` is the plugin's own |
| What does a page consist of? | Blocks of data. Never HTML, CSS, scripts, SVG or frames | Only Mint's own parts follow the themes; the page policy allows only Mint's scripts |
| Who acts for a member? | Their own app, with their own session, when they tap | The plugin holds no key |
| What counts as allowed? | The installed, signed `plugin.json`, not what the program says | That is what somebody agreed to |
| More programs? | Children of the plugin's program | Same box, same stop, same log |
| On the web too? | No. Only plugins installed in the launcher can be features | Who listens to what stays on the server |

The program still runs with the rights of Mint's user, as the install question says. This contract limits what Mint hands over and shows. It doesn't limit what a dishonest program could read from the disk.

## 2. `plugin.json`

`feature` is optional and sits next to `account`.

```json
{
  "id": "showcase",
  "name": "Song Garden",
  "version": "0.1.0",
  "maker": "The Mint authors",
  "description": "Songs you play grow into flowers. It shows everything a Mint plugin can do.",
  "icon": "icon.svg",
  "protocol": 2,
  "does": ["catalog", "feature"],
  "runs_for": ["plugins"],
  "hosts": [],
  "build": { "manifest": "Cargo.toml", "binary": "mint-plugin-showcase" },
  "feature": {
    "contract": 1,
    "icon": "flower",
    "colors": ["#1f8f5f", "#e8a93a"],
    "pages": [
      { "id": "garden", "name": "Garden", "icon": "flower", "menu": true },
      { "id": "plant", "name": "Plant" },
      { "id": "book", "name": "Flower book" },
      { "id": "neighbours", "name": "Neighbours" },
      { "id": "bouquet", "name": "Bouquet" },
      { "id": "manage", "name": "Look after the gardens", "for": "admins" }
    ],
    "home": true,
    "panel": { "name": "Plant", "icon": "sprout" },
    "actions": [
      { "id": "plant", "name": "Plant in my garden", "icon": "sprout", "on": ["song"] },
      { "id": "plant_best", "name": "Plant songs from this album", "icon": "sprout", "on": ["album"] }
    ],
    "settings": {
      "member": [
        { "id": "garden_name", "kind": "text", "label": "Name of your garden", "max": 40, "default": "" },
        { "id": "sky", "kind": "choice", "label": "Sky", "default": "real",
          "options": [{ "value": "real", "label": "Like outside" }, { "value": "day", "label": "Always day" }, { "value": "night", "label": "Always night" }] },
        { "id": "auto", "kind": "switch", "label": "Plant songs when I finish them", "default": true },
        { "id": "shared", "kind": "switch", "label": "Let neighbours see my garden", "default": false }
      ],
      "server": [
        { "id": "speed", "kind": "choice", "label": "How fast plants grow", "default": "usual",
          "options": [{ "value": "slow", "label": "Slowly" }, { "value": "usual", "label": "Usual" }, { "value": "fast", "label": "Fast, for trying it out" }] },
        { "id": "waterings", "kind": "slider", "label": "Waterings a day for each plant", "min": 1, "max": 5, "step": 1, "default": 3 },
        { "id": "visitors", "kind": "switch", "label": "Neighbours can water each other’s plants", "default": true },
        { "id": "magic_word", "kind": "secret", "label": "Magic word", "help": "Whoever says it in their garden gets a golden seed." }
      ]
    },
    "hears": ["played", "liked", "unliked"],
    "knows": ["names"],
    "may": ["notices", "playlists"],
    "schedule": [
      { "id": "weather", "name": "Change the weather", "minutes": 30 },
      { "id": "night", "name": "Let the gardens rest", "at": "04:00" },
      { "id": "bouquet", "name": "Tie the bouquets", "at": "18:00", "on": "sunday" }
    ],
    "services": [{ "id": "painter", "name": "Painter", "about": "Paints the gardens and makes their sounds" }]
  }
}
```

| Field | Rules |
| --- | --- |
| ids | 1 to 40 of `a-z 0-9 _ -`, unique in their list; names 1 to 40 characters |
| `contract` | 1. A higher one switches only the feature part off: "Song Garden’s pages need a newer Mint." |
| `icon` | a name from section 6.5; an unknown one shows `puzzle`; a page, entry or panel that names none has the feature’s |
| `colors` | two `#rrggbb` |
| `pages` | 1 to 12, at most 2 with `menu`. `for` is `members` (usual) or `admins` |
| `actions` | up to 4; `on` is `song` and/or `album` |
| `settings` | up to 20 on each side; fields as in 7.4. `secret` only for `server` |
| `hears` | `played`, `liked`, `unliked` |
| `knows` | `names` |
| `may` | `notices`, `playlists` |
| `schedule` | up to 8; either `minutes` (5 to 1440) or `at` (`HH:MM`, with `on` a weekday or left out), in the server's time zone |
| `services` | up to 4; shown to administrators |
| whole object | at most 16 KiB |

`mint source build` refuses a file that breaks a rule. An installed Mint is more forgiving: unknown words in `hears`, `knows`, `may` and `on` are left out, and an entry it can't read is left out with a trouble on the admin card. The rest of the plugin always keeps working. The program must also answer `/v2/about` with `feature` in `does`.

### What people read before they install

`Feature::asks()` turns the object into a sorted list of words, and `sentences(asks)` turns those into text. Both are used by the launcher and by Mint's pages.

| Word | Sentence |
| --- | --- |
| `shows:page`, `shows:home`, `shows:panel`, `shows:actions` | one sentence: "Adds pages, a card on Home, a tab in now playing and entries in song menus." |
| `shows:admin` | "Adds a page for administrators." |
| `hears:played` | "Learns which songs members play. Never during a private session." |
| `hears:liked` (also for `unliked`) | "Learns which songs members like." |
| `knows:names` | "Sees members’ names." |
| `may:notices` | "Can send members messages in the app." |
| `may:playlists` | "Can offer members a playlist to save." |
| `may:spotify` | "Takes over the Spotify app that was set up in Mint, with its keys." Only for the plugin that Spotify import moved to |
| `schedule` | "Does some work by itself at set times." |
| `service:<id>` | "Runs another program: Painter." |
| any feature | "Keeps its own data on this server." |

The words of the parts in section 11 are there.

`mint source build` writes `asks` into that version's entry in the signed list (optional, so older launchers ignore it). After fetching, the launcher compares the package with the list. A package that asks for more than the list says is refused: "Its package asks for more than its source says. Its maker has to build the source again with a newer Mint."

**Updates.** An automatic update never brings in a word that the installed version didn't have. It stays at "Song Garden 0.2.0 wants more than before: … Install it yourself: `mint plugins install showcase`". `feature::new_asks(old, new)` is one function, so that the checker's rule for hosts can join it later.

## 3. The launcher

1. **Surroundings.** In `plugin_command`, a feature gets `MINT_PLUGIN_DATA=<home>/data/plugins/<id>` and `MINT_PLUGIN_CACHE`. The launcher makes the data folder, mode 0700. `MINT_HOME` goes to a `catalog` as today, but not to one that is also a feature and has no `account`.
2. **Telling mintd.** An entry in `run/plugins.json` gets `"manifest": "<home>/plugins/<id>/current/plugin.json"`, only for features. It must be the path with `current`, not the resolved version folder: otherwise every update would change the file and restart Mint. A plugin that came with the release has its path there.
3. **Backup.** Data goes into the copy as one flat file, `plugin-data.<id>.zip`, because `copy_out` copies files and no folders. At most 1 GB before packing; more is left out, with a `plugin-data.<id>.left-out` beside the others, and noted in the backup status. The check for free space counts the data as well. Everything in the data folder is saved, unless it has a folder `backup/`: then only what is in there. Restoring unpacks it into the data folder before the plugin starts, with the usual guard against paths that lead outside. Data of a plugin that the copy knows nothing about belongs to members who don't exist there: it moves to `data/plugins/.before-<time>-<id>`. If it was only left out, it stays where it is and the launcher says so. The rule for makers: every file is complete at any moment (write a new one, then rename), or put finished copies into `backup/`.
4. **Removing** keeps the data folder and says: "Its data is kept in …; delete the folder if you don’t need it any more." The cache goes, as today. Its settings, secrets and what it calls each member stay in the database. All of that is for a plugin from the same source only: `data/plugins/.from-<id>` and `plugin_features.maker` hold the source's key. One with the same id from another source is refused while the first is installed; afterwards it begins anew, the old data moves to `data/plugins/.before-<time>-<id>`, and Mint forgets settings, secrets, names, events and messages of the first.
5. **Volunteers' computers** never offer or run a plugin with `feature`, as its data lives on the server.
6. **Undo.** An older version can start on data of a newer one. Makers may change stored data only so that the version before still reads it.

**More programs.** `<program> serve` starts its children itself, restarts them after 1 s up to 60 s, and reports them in `/v2/about`:

```json
"services": [{ "id": "painter", "state": "running", "since": 1766000000000, "note": "" }]
```

`state` is `starting`, `running` or `stopped`. They talk over stdin and stdout, one JSON line each, which also works inside the checker's box. The launcher already stops the whole process group.

## 4. Mint asks the plugin

Same bearer token and `x-mint-plugin-protocol: 2` as everything else. Times are Unix milliseconds.

| Address | Question | Answer | Waits |
| --- | --- | --- | --- |
| `POST /v2/feature/screen` | `{page, item?}` | a `Screen` | 8 s |
| `POST /v2/feature/home` | `{}` | `{"card": Card}` or `{"card": null}` | 2.5 s |
| `POST /v2/feature/panel` | `{song}` | `{"blocks": [], "colors"?}` | 4 s |
| `POST /v2/feature/companion` | `{}` | `{"companion": Companion}` or `{"companion": null}` | 4 s |
| `POST /v2/feature/act` | `{act, with, input, from, about?, press}` | a `Reply` | 15 s |
| `POST /v2/feature/events` | `{"events": []}`, up to 100 | `{"ok": true}` | 15 s |
| `POST /v2/feature/tick` | `{id, due, late}` | `{"ok": true}` | 60 s |
| `POST /v2/feature/news` | `{epoch, after, wait}` | `{epoch, news: []}` | `wait` + 10 s |
| `GET /v2/art/…` | | a png, jpg or webp of at most 8 MB | 15 s |

Every POST body also has:

```json
{
  "who": { "id": "m_8JcQv0…", "name": "Ada", "admin": false, "settings": { "auto": true } },
  "server": { "speed": "usual", "waterings": 3, "visitors": true, "magic_word": "chlorophyll" },
  "app": { "ui": 1, "look": "press", "light": true, "wide": false }
}
```

- `who` is missing for `events`, `tick` and `news`; `app` is missing for those too. `server` is always there, secrets included, so a plugin needs no settings file and no restart.
- `who.id` is random, made once per member and plugin. Two plugins can't compare members. It is never Mint's own id.
- `name` is there only with `knows: names`. Cookies, tokens, addresses, e-mail and the client's headers are never passed on.
- All settings are complete: what nobody set has its default.
- `app.look` is for plugins that want to go further. A page must look right without it.

Answers: `200`; `404` for "That isn’t here any more."; `422 {"error": "…", "field"?: "name"}` is shown to the person as written, at most 200 characters, under that field if there is one. Anything else is a trouble. Only a failed connection is tried again (`screen`, `home`, `panel`, `act`: up to 3 s, for a plugin that is restarting). Once the plugin has received an `act`, it is never sent again. `press` is a UUID made per tap, so a plugin can tell a repeat.

`act` in detail:

```json
{ "act": "water", "with": { "plant": "p42" }, "input": {}, "press": "…uuid…",
  "from": { "place": "page", "page": "plant", "item": "p42" } }
```

- `place` is `page`, `home`, `panel`, `artist`, `companion`, `menu` or `notice`. A form in a sheet keeps the place and the song or album of what opened it, so one that a menu entry opened also says `menu`.
- An entry in a menu sends its action's id as `act`, with `about`: for a song `{"kind": "song", "song": Song}`, for an album `{"kind": "album", "title": "…", "songs": [Song]}` (up to 100). The app sends ids; Mint looks the songs up and leaves out those this member can't play.
- **An `act` that starts with `admin.` reaches the plugin only from administrators.** Mint checks it.

`Song` is always the same:

```json
{ "id": "…uuid…", "title": "Clair de Lune", "artist": "Claude Debussy", "album": "Suite bergamasque", "seconds": 301, "color": "#5a7fb0" }
```

`color` is the strongest colour of the cover if Mint has the picture on the disk, else `null`. `album` and `seconds` can be `null`.

### Events

```json
{ "events": [
  { "id": "…uuid…", "kind": "played", "at": 1766000000000, "who": { "id": "m_8JcQv0…", "name": "Ada", "settings": {} }, "song": {}, "listened": 298, "completed": true },
  { "id": "…uuid…", "kind": "liked", "at": 1766000000000, "who": {}, "song": {} }
], "server": {} }
```

| Kind | When | Asked for |
| --- | --- | --- |
| `played` | a play was written into history. Private sessions, plays under a second and cleared history are already left out there | `hears: played` |
| `liked`, `unliked` | only when something really changed | `hears` |
| `settings` | a member changed their settings for this plugin, or turned it off or on again. `"on": false` means that they don't want it now: show nothing of theirs to others until it is `true` again, but keep it | always |
| `left` | `"why": "deleted"` (the account) or `"erased"` (they asked for it). `who` has only the id. Delete everything about them | always |

Delivered in order, at least once. A plugin remembers the ids of the last 1,000. `200` removes them; anything else is tried again after 10 s, doubling up to an hour. Events older than 7 days or above 10,000 are dropped with a trouble; `left` never is. Plays of a phone that was offline arrive later, with their own time.

### Ticks

mintd keeps the schedule and remembers the last run. Times are the server's local time, and plugins run in the same time zone. After downtime a missed one runs once, with `"late": true`. Failed ticks are tried three times, a minute apart, then count as trouble. "Run now" sends the same question with `due` now.

### News: live updates and messages

Mint always holds one question open. The plugin answers as soon as it has something newer than `after`, or with an empty list after `wait` (25) seconds.

```json
{ "epoch": "b1f0…", "news": [
  { "n": 7, "to": "m_8JcQv0…", "changed": ["garden", "plant/p42", "home", "panel"] },
  { "n": 8, "to": "everyone", "changed": ["neighbours"] },
  { "n": 9, "to": "m_8JcQv0…", "notice": { "key": "bloom:p42", "title": "Clair de Lune is in bloom", "text": "It took five plays.", "icon": "flower", "page": "plant", "item": "p42" } } ] }
```

- The plugin keeps at least its last 500 entries and gives up to 500 at a time, the oldest first. `epoch` is new with every start. Mint first asks with `epoch: null, after: 0`; a new epoch starts again at the first entry.
- **A new epoch also makes mintd read `plugin.json` again**, so a plugin's update needs no restart of Mint.
- `to`: a member's id, `everyone` or `admins`. `changed` names pages (`page` or `page/item`), `home`, `panel`, `artist` or `companion`.
- **Mint puts news together.** What one answer holds becomes one event for each `to`, with each page named once; more than 50 pages are shortened to their names without items. There is at least a second between two rounds, and a pause after every 16 events. So name pages freely, and for something that touches everybody use one entry to `everyone`, not one for each member.
- `notice` needs `may: notices` and one member in `to`. Title up to 80 characters, text up to 200. The same `key` for the same member counts once, forever. At most 20 a day per member; more are dropped with a trouble.
- `picture` (an `art/…` path) may stand in place of `icon`.

## 5. What the apps ask Mint

New module `services/api-rs/src/plugins/feature/`. `{id}` is the plugin's id, such as `showcase`.

| Route | Who | What |
| --- | --- | --- |
| `GET /api/features/home` | member | `{"cards": [{"feature": "showcase", "card": Card}]}`, late ones left out |
| `GET /api/features/{id}/screen/{page}[/{item}]` | member; pages `for: admins` need that role | a `Screen` |
| `GET /api/features/{id}/panel?song=<uuid>` | member who may play it | `{"blocks": [], "colors"?}` |
| `POST /api/features/{id}/act` | member | a `Reply` |
| `GET, PUT /api/features/{id}/settings` | member | own settings |
| `POST /api/features/{id}/erase` | member | sends `left`, forgets the member's id, settings and messages |
| `GET, PUT /api/features/{id}/server` | administrator | server settings, services, schedule, trouble |
| `POST /api/features/{id}/run/{tick}` | administrator | runs a tick now |
| `GET /api/features/notices`, `POST /api/features/notices/seen` | member | the last 50; `{"ids": []}` or `{"all": true}` |

Reads take `?ui=1&look=press&light=1&wide=0`; left out means `ui=1`, `plain`, dark, narrow. Server settings don't live below `/api/admin/`, because the apps' sign-in is refused there.

**Rules**, all in one function `admit()`:
1. `billing::member`, `member_body` and `admin_only`, which include the same-origin check.
2. The plugin is on, has a readable `feature`, and this member hasn't turned it off. Otherwise 404 "This isn’t here any more." (Settings stay reachable for a member who turned it off, and for an administrator the pages `for: admins` and their `admin.` acts.)
3. `page` must be in the manifest. `item`: 1 to 100 of `A-Za-z0-9_-`.
4. Per member and plugin, 240 reads and 60 acts a minute; per plugin 16 questions at once, of which one member has at most 4. Above that 429 "That was a lot at once. Try again in a moment."
5. Question at most 64 KB, answer at most 512 KB. Answers go out `private, no-store`; the plugin's headers are dropped.
6. A plugin that is down or answers nonsense gives **424** `{"error": "Song Garden isn’t answering right now."}` and a trouble on its card. Not a 5xx: those are counted as faults of Mint itself, and phones may take them for a server that is gone.

**Act from the app:** `{act, with?, input?, from, about?: {kind, id?, title?, songs?: [uuid]}, press}`.

**Member's settings:**

```json
{ "on": true, "notices": true, "knows": ["Learns which songs members play. Never during a private session."],
  "fields": [{ "id": "auto", "kind": "switch", "label": "Plant songs when I finish them", "value": true }] }
```
`PUT` takes any of `on`, `notices` and `values: {id: value}`, and answers like `GET`. `null` as a value empties the field: it is as in the beginning, a secret is gone, and one that is `needed` without a default is refused with "This is needed." An empty text stays an empty text.

**Server settings** have `fields` in the same form; a `secret` has no `value` but `"saved": true`. Beside them: `asks` (sentences), `services` (from `/v2/about`), `schedule: [{id, name, last, next, trouble}]`, `waiting` (events), `trouble`, `troubleAt`, `pages` (those for administrators).

Mint checks every value against its field, in forms and in settings, before the plugin sees it.

### Checking what goes out

`screen.rs` reads the plugin's blocks into Rust types and writes them again, so nothing unknown gets through.

- At most 60 blocks, 300 entries in all, 4,000 characters per text. Too much is cut, never refused.
- An unknown block becomes a `text` with its `alt`, or is left out.
- **Pictures:** a plugin writes `"art/bed/3f9c.png"`. Mint turns it into the signed `/api/plugins/{uuid}/picture` address it already has for covers. Anything else is left out. Mint keeps pictures for a month, so one that changes needs a new name.
- **Songs:** see 7.2. Those this member can't play are left out.
- **Links:** `open` only to pages of a fixed list, `web` only `https://`.
- Taps the manifest doesn't allow (`playlist` without `may`, `admin.` acts for members, pages for administrators) are left out together with their button, row or spot; a card only loses its tap. A block with nothing left in it goes too.

### Telling the apps what there is

`/api/browser-auth/session` (both places in `browser_auth.rs`) gets a third field next to `user` and `sources`:

```json
"features": [{
  "id": "showcase", "name": "Song Garden", "icon": "flower", "colors": ["#1f8f5f", "#e8a93a"], "on": true,
  "pages": [{ "id": "garden", "name": "Garden", "icon": "flower", "menu": true, "admin": false }],
  "home": true, "panel": { "name": "Plant", "icon": "sprout" },
  "actions": [{ "id": "plant", "name": "Plant in my garden", "icon": "sprout", "on": ["song"] }],
  "notices": true, "unseen": 2
}]
```

Pages for administrators are sent only to them. A feature the member turned off has `"on": false` and is shown in Settings only. The answer never waits for a plugin.

**Live events**, type `feature`:

| Channel | `data` |
| --- | --- |
| `mint:user:<uuid>` | `{"id": "showcase", "changed": ["garden", "home"]}` |
| `mint:user:<uuid>` | `{"id": "showcase", "notice": {"id": 31, "title": "…", "text": "…", "icon": "flower", "picture": null, "page": "plant", "item": "p42"}}` |
| `mint:public` | exactly `{"list": true}`: ask for the session again |

| `mint:members` | `{"id", "changed"}` for `everyone`: each connection that is signed in hears it once, however many members there are |
| `mint:admin` | the same for `admins`, and for pages of administrators |

`realtime-rs::valid_event` allows `feature` on these channels, and on the public one only with exactly that. Only `changed` goes to everybody, never a notice or a name. An app whose connection was away asks for everything that is open again as soon as it is back, because nothing is kept for it. `list` is sent after a switch in the admin portal and after `plugin.json` was read again, so places come and go within a second.

### Database

`services/bootstrap-rs/migrations/0048_plugin_features.sql`.

```sql
CREATE TABLE plugin_features (
  plugin_id uuid PRIMARY KEY REFERENCES plugins(id) ON DELETE CASCADE,
  settings jsonb NOT NULL DEFAULT '{}',
  secrets jsonb NOT NULL DEFAULT '{}',      -- each through secrets::encrypt_secret
  ticks jsonb NOT NULL DEFAULT '{}',        -- {"night": {"last": ms, "trouble": null}}
  epoch text, after bigint NOT NULL DEFAULT 0,
  maker text                                -- the key of its source, see 4.4
);
CREATE TABLE plugin_members (
  plugin_id uuid NOT NULL REFERENCES plugins(id) ON DELETE CASCADE,
  user_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  alias text NOT NULL UNIQUE,
  enabled boolean NOT NULL DEFAULT true,
  notices boolean NOT NULL DEFAULT true,
  settings jsonb NOT NULL DEFAULT '{}',
  PRIMARY KEY (plugin_id, user_id)
);
CREATE TABLE plugin_events (
  n bigserial PRIMARY KEY, id uuid NOT NULL DEFAULT gen_random_uuid(),
  plugin_id uuid NOT NULL REFERENCES plugins(id) ON DELETE CASCADE,
  kind text NOT NULL, alias text NOT NULL, track_id uuid,
  data jsonb NOT NULL DEFAULT '{}', at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX plugin_events_next ON plugin_events (plugin_id, n);
CREATE TABLE plugin_notices (
  id bigserial PRIMARY KEY,
  plugin_id uuid NOT NULL REFERENCES plugins(id) ON DELETE CASCADE,
  user_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  key text NOT NULL, data jsonb NOT NULL, at timestamptz NOT NULL DEFAULT now(), seen boolean NOT NULL DEFAULT false,
  UNIQUE (plugin_id, user_id, key)
);
CREATE INDEX plugin_notices_mine ON plugin_notices (user_id, at DESC);
```

**One row in `plugins` for each feature**, key `program:<id>`, so the switch and the pictures work as they are. A feature without music gets the placeholder manifest that `greet()` already writes, and nobody asks it for another. `Plugin::read` finds programs that do `catalog` *or* `feature`. `enabled()`, which all music code uses, leaves out those without `catalog`. `helpers()` leaves out features.

**Writing events.** One `INSERT … SELECT` in the same transaction as what happened, as `listenbrainz_plays` does it. A small list in memory of which feature hears what keeps it free when there is none. The hooks:
- `record_history_in_tx`, when `recorded`
- `set_like_in_tx`, when a row was inserted or deleted
- `account_removal::remove`, before the member's row goes

A member's `plugin_members` row is made when it is first needed, also by an event.

## 6. Blocks

Types in TypeScript: `packages/client/src/feature-ui.ts` (zod). In Rust: `services/plugin-rs/src/feature.rs`. Where what a plugin writes differs from what an app reads, both are shown.

### 6.1 Screen, reply, parts

```ts
type Screen = { title: string; colors?: [string, string]; tint?: Picture; blocks: Block[]; more?: Button[] /* ≤6, the ⋯ menu */; refresh?: number /* seconds, ≥30 */ };
type Reply = { say?: string; screen?: Screen; refresh?: boolean; close?: boolean; do?: Tap[] /* ≤3 */ };
type Sheet = { title: string; blocks: Block[] /* no tabs, no sheet inside */ };
type Button = { label: string; icon?: Icon; tone?: "main" | "plain" | "danger"; tap: Tap };
type Picture = string;  // plugin: "art/bed/3f9c.png"   app: "/api/plugins/…/picture?url=…&key=…"
type Tone = "plain" | "accent" | "good" | "warn" | "danger";
```

`say` is a toast. `screen` replaces the page without asking again. `refresh` loads the page, card or panel again. `close` closes the sheet. `do` may hold `page`, `open`, `play`, `queue`, `playlist`, `copy`, `link` and `sheet`. There, `{"page": "garden", "instead": true}` takes the place of the page that was pressed on, for one that is gone: Back never leads to it again.

### 6.2 Songs

| A plugin writes | An app reads |
| --- | --- |
| `{"song": "…uuid…", "note"?: "Bud"}` | `{"track": {"id", "title", "artist", "album", "thumb", "seconds", "explicit", "artistId", "albumId"}, "note"?}` |
| `{"own": CatalogItem, "note"?}`: an entry exactly as in its catalog's lists | `{"found": PluginRow, "note"?}`: exactly a row of `/api/plugins/search`, so both apps draw and play it as they do there |

`CatalogItem` goes through `catalog::item` and `remember()`, like one that was listed. `own` needs `catalog` in `does`.

### 6.3 Taps

Exactly one key, except where shown.

| Tap | What happens |
| --- | --- |
| `{"page": "plant", "item"?: "p42"}` | a page of this feature |
| `{"open": "home" \| "search" \| "library" \| "liked" \| "settings"}` | a page of Mint |
| `{"own": CatalogItem}` (album, artist or playlist) | the app gets `{"album": id}` or `{"artist": id}` and opens Mint's page |
| `{"web": "https://…"}` | opens outside Mint, after showing the host |
| `{"play": [SongRef], "at"?: 0}`, `{"queue": [SongRef]}` | Mint's player |
| `{"playlist": {"name", "songs": [uuid]}}` | the app makes an ordinary new playlist with the member's session, then offers **Open** |
| `{"copy": "text"}` | copies, with a toast |
| `{"link": "plant", "item"?: "p42"}` | copies the web address of that page, which the plugin itself doesn't know |
| `{"sheet": Sheet}` | a dialog on the web and in wide windows, a bottom sheet on phones |
| `{"act": "water", "with"?: {…≤2 KB}, "ask"?: {"title", "text"?, "yes"?, "danger"?}}` | asks first if told to, then asks the plugin |

### 6.4 The 16 blocks

| `kind` | Fields | Web | Phone, Windows |
| --- | --- | --- | --- |
| `hero` | `kicker?, title, text?, picture?, round?, buttons? (≤3)` | `PageArt`, `usePageWash` | `CollectionHeader`, `useWash` |
| `heading` | `title, text?, button?` | section heading as on Home | `Heading` |
| `text` | `text` (Mint's Markdown) | `RichText` | `RichText` |
| `notice` | `tone, title?, text, icon?, button?` | `ui-card` | `skin().face` |
| `scene` | `picture, ratio (0.5 to 3, width by height), alt, spots? (≤24: {x, y, w, h, label, tap})`, places from 0 to 1 | picture with real buttons on it | `Image` with `Pressable`s |
| `cards` | `as: "shelf" \| "grid" \| "feature", title?, text?, cards (≤60)` | `Shelf`+`Card`, the same in a grid, `FeatureCard` | `Shelf`+`CoverCard`, `useColumns`, `FeatureCard` |
| `rows` | `title?, rows (≤100)` | rows in `ui-card` | settings `Row` style |
| `songs` | `title?, numbered?, songs (≤200)` | Mint's song rows | `TrackRow`, `SongRow` |
| `stats` | `stats (2 to 6: {value: text, label, icon?, tone?})` | tiles | tiles, two or three by row |
| `progress` | `label, text?, tone?` and `value` (0 to 1) or `live: {"from", "to"}` | bar | bar |
| `bars` | `title?, text?, bars (≤31: {label, value, text?})` | small chart, accent colour | the same, plain `View`s |
| `tabs` | `tabs (2 to 5: {name, page, item?})` | `Tabs` | `Tabs` |
| `buttons` | `buttons (≤4)` | `Button` | `Button` |
| `form` | `fields (≤12), button: text, act, with?` | `Field`, `Input`, `Switch` | `Field`, choices in a sheet |
| `empty` | `icon, title, text?, button?` | Mint's empty state | Mint's empty state |
| `companion` | `companion` (section 12.4) | the creature, large, with its words and buttons | the same |

Every block may have `alt`, shown by a Mint that doesn't know its kind.

```ts
type Card = { title: string; text?: string; kicker?: string; picture?: Picture; icon?: Icon; colors?: [string, string]; round?: boolean; badge?: string; tap?: Tap; play?: SongRef[] };
type Row = { title: string; text?: string; icon?: Icon; picture?: Picture; value?: string; badge?: string; tone?: Tone; tap?: Tap;
             switch?: { on: boolean; act: string; with?: object }; menu?: Button[] /* ≤6 */ };
type Field = { id: string; label: string; help?: string; needed?: boolean } & (
  | { kind: "switch"; value?: boolean }
  | { kind: "choice"; options: { value: string; label: string }[] /* 2 to 12 */; value?: string }
  | { kind: "text"; max?: number /* ≤2000 */; long?: boolean; placeholder?: string; value?: string }
  | { kind: "number" | "slider"; min: number; max: number; step?: number; value?: number }
  | { kind: "time"; value?: string /* "07:30" */ }
  | { kind: "secret"; saved?: boolean });
```

In `plugin.json` a field's `value` is called `default`.

- A switch in a row moves at once, sends `input: {"on": true}`, and moves back if it fails. A form sends `input` by field id.
- **`live`** makes a panel feel alive without any traffic: the app moves the bar from `from` to `to` with the position of the playing song.
- `tabs` marks the page that is open. A tab replaces the page; Back leaves the feature.
- `bars` has one series and one colour, a name for screen readers, and shows its numbers on hover or tap.

### 6.5 Icons

Mint's line icons by these names, and nothing else: `sprout flower leaf tree sun moon cloud rain snow wind drop flame star heart sparkles trophy medal gift calendar clock bell music disc headphones mic singer radio list play shuffle people person home map compass camera picture book pencil trash plus check settings shield lock eye download upload refresh search chart bolt game puzzle`. The list is in `packages/client/src/feature-icons.ts`; each app maps it once, in its own new file. Pixel themes get pixel versions of `sprout`, `flower`, `drop`, `bell` and `puzzle`; the rest fall back as today.

### 6.6 Rules for drawing

1. **Only Mint's own parts and classes** (`ui-card`, `ui-primary`, `ui-field`, `shelf`, `feature-card`, `media-tile`, `page-wash`; on phones `styles()`, `skin()`, `Text` from `ui/text`). That is how themes reach them. The new folders hold no colour value, no radius, no font and no theme's name; a test looks for those.
2. **Colour from content.** The wash comes from `tint`, else the hero's picture, else `colors`, else the feature's colours. Phones bright, web calm, pages for administrators none.
3. **Pictures wear the theme.** `looks::covers` goes around the plugin picture route too, and `coverUrl` in both apps also adds `look=` to `/api/plugins/…/picture`. Today it crops to a square. It must keep the shape of a picture that is wider or higher than 1.2 to 1: twice as many pixels along the short side as a cover has, because a scene is shown large, and at most three times that along the long one. Square covers must come out exactly as before. A painted garden is then pixels in Blocks, four greens in Pocket and ink in Press.
4. **One order of blocks everywhere.** Wide windows may put `stats` in one row and more cards side by side, nothing else. Pages are one column, at most 1100 px.
5. Nothing is embedded: no border around the page, no second scrolling area, no other font size.

## 7. Every place, in every app

| Place | Web | Phone | Windows (wide) |
| --- | --- | --- | --- |
| **Page** | `/app/plugin/<id>/<page>[/<item>]`, own lazy chunk, title in `look-parts.tsx` | `Route` kind `plugin` with `id: "showcase"` and new fields `page`, `item`; in `heroPages` if it starts with a hero | the phone's screen, centred |
| **Menu** | `app-places` after Your Library, with `place-name` and `data-place="plugin"`; a dot for unseen messages. Up to 3 entries, then **More** | a coloured tile in Library beside Liked and Downloads, drawn as those are. No tab | a row in `Wide.tsx`'s sidebar, same rule |
| **Home** | `FeatureCard` after Liked Songs in `Features`, fetched apart from Home; no gap while it loads | `FeatureCard` at the same place | same |
| **Now playing** | a tab beside Queue and Lyrics, and a card on narrow screens | a tab beside Lyrics, DJ and Up next | an entry in `PANELS` and a button in the player bar |
| **Song menu** | one line `<FeatureActions …/>` in `PlayerMenu`, before "Report a problem" | one line in `trackActions.tsx`, before "Report a problem" | same |
| **Album menu** | one line in `library-menu.tsx` | one line in `ItemMenu.tsx` | same |
| **Settings** | section **Plugins**, a card for each feature | row **Plugins**, then a page for each | same |
| **Messages** | toast with **Open**; a bell in Home's header, only if a feature may send messages; a list in a dialog | toast with **Open**; the bell; a bottom sheet | same |
| **Administration** | card in Admin portal → Plugins: what it adds, **Open**, **Settings** (a dialog). Its pages for administrators at `?tab=plugin:<id>` under `AdminHeader`, calm | the page's ⋯ menu and Settings → Plugins → "Look after the gardens", administrators only | same |

Details:

- **Themes with one row of places** (blocks, desktop95, terminal, hifi, arcade, press): one entry, the feature itself, or **Plugins** with a menu if there are several. In Blocks, `data-place` draws an item picture by CSS: `plugin` gets its icon instead. Pocket's d-pad has no free place, so there the entry goes next to the account.
- **Web at phone width:** the bottom bar stays as it is. Home's card and a tile on the Library page lead there.
- **More than one panel:** one tab **More**, with a chip for each. With an empty answer the tab says "Nothing here for this song." It keeps its content while the next song loads.
- **Menus never wait:** entries come from the session. Songs not in the library yet have no entry. An album's songs are found the way "Add to playlist" in the same menu finds them.
- **A pressed button** shows its wait, can't be pressed twice, and is free again after the answer.
- **Links:** `plugin/<id>/<page>[/<item>]` in `packages/client/src/links.ts` and `linkRoute.ts`, so shared links and `mint://` open the page.
- **Settings of a member:** "Use Song Garden", its fields, "Messages from Song Garden", "What it learns", and **Erase my data**, which asks first.
- **Counting use:** one name, `screen:plugin`.

**What Mint draws itself**

| State | What is shown |
| --- | --- |
| Loading | what was there before, at once; else shapes of a hero and three rows, after 300 ms |
| Not answering | "Song Garden isn’t answering right now." with **Try again**. What was on screen stays, with a quiet line. Nothing at all on Home |
| Offline | phones show the saved page; buttons that need the plugin are dimmed, with "Connect to Mint to do this." `client.ts:104` gets `features/(home\|[^/]+/(screen\|panel))` |
| Switched off, removed | all places go; an open page says "This isn’t here any more." and leads Home |
| Too new | if nothing on a page can be drawn: "Update Mint to see this page." |

## 8. Old apps, old servers, new contracts

| Case | What happens |
| --- | --- |
| Older app, new server | zod drops `features`; unknown live events are ignored; pictures and lists are as before |
| New app, older server | no `features`, so nothing is shown and nothing asked. No `voice` either: singing was built in then, so its button stays. No `host` either, and this app doesn’t know how to run the DJ that was built in then, so it shows none until the server is updated |
| App with the DJ built in, new server | `/api/player/djx` and what is below it lead to the plugin, so its DJ goes on with the plugin’s personas and voice. Without the plugin it has no server voice |
| Newer plugin, older Mint | it ignores `feature`; music of a plugin that is also a `catalog` works |
| Windows app already installed | nothing in the shell changes; the pages come with the web export |
| Newer block or field | dropped by the server, or by the app |

`contract` rises only when something that exists changes its meaning. New blocks, fields, events and places are additions. `app.ui` tells a plugin what the app knows.

## 9. Song Garden, the showcase

A repository of its own, id `showcase`. Rust, no internet (`"hosts": []`), no code from Mint's repository: it speaks the wire by itself, as Free music does, so that its `src/mint.rs` is the file others copy.

**The idea.** Every song you finish becomes a plant in your garden. Play it again and it grows; like it and it gets a golden rim. A flower has the colour of the song's cover and a shape that comes from the song, so two people with the same song grow the same flower. On Sunday your week's best flowers become a bouquet you can save as a playlist.

**Rules**

| | Slow | Usual | Fast |
| --- | --- | --- | --- |
| Waterings to sprout, bud, flower | 2, 5, 9 | 1, 3, 5 | 1, 2, 3 |

- A finished play (`completed`, or four minutes) is one watering. So are the **Water** button (once a day for each plant), a neighbour's help (once a day for each neighbour) and rain. `waterings` is the most a plant takes in a day.
- A like adds two waterings, once. `unliked` takes the golden rim away.
- A plant left alone for 21 days sleeps; one play wakes it. Nothing ever dies.
- The bed shows the 12 plants watered last. The flower book has all, up to 1,000.

**Pages**

1. **Garden.** The bed as a `scene`: each plant can be tapped. `hero` with the garden's name, "12 plants, 3 in bloom" and **Play my garden**; `tabs` to Flower book, Neighbours and Bouquet; `stats`; `songs` "Thirsty today"; `bars` of waterings in the last 14 days. New: `empty` "Finish any song and something will come up." The ⋯ menu has "Say the magic word" (a sheet with a form; a wrong word shows its message under the field) and "Copy a link".
2. **Plant** (`plant/<id>`). The flower as hero, `progress`, the song as a real row, its diary as `rows`, buttons **Water**, **Rename** (sheet, form) and **Dig up** (asks first).
3. **Flower book.** `cards` as a grid of all plants, with stage as badge.
4. **Neighbours.** `rows` of members who share theirs, with names and **Water a plant**; a `notice` if sharing is off, with a button that leads to Settings.
5. **Bouquet.** This week's flowers as a painted picture, `songs`, **Save as playlist**; earlier bouquets as a shelf.
6. **Look after the gardens** (administrators). Totals, `rows` of the liveliest gardens, **Make it rain** (asks first), **Send me a test message**, a form "Garden hours" with every kind of field, the painter's state, and the checklist below.

**Other places.** Home card: "Clair de Lune is in bloom" with its flower. Panel: this song's plant, `progress` with `live` ("Finish this song and it grows"), **Water**; it changes by itself seconds after the play counts. Song menu: plants it. Album menu: a sheet with a switch for each of up to 12 songs, to pick which ones.

**The painter** is the second program, `<program> painter`. Jobs and answers are JSON lines. It paints with `tiny-skia`: scenes of 1600×1000 (a sky for the time of day and weather, two rows of hills, the bed in three depths, a little lean and shadow for each plant), single flowers of 800×800 on a soft backdrop of their colour, and covers. Six shapes, five stages. No words in pictures. A picture's name is a hash of what it shows. It also makes the sounds. If it dies, the garden's pages work on with what is painted, and the checklist and card say so.

**Garden sounds** is the catalog: one album, *Garden Sounds* by *The Garden*, with four made recordings of 75 to 120 seconds (Rain on Leaves, Night Crickets, Wind Chimes, Morning Birds), WAV at 44.1 kHz and 16 bits, with covers, quality, licence CC0, timed lyrics of four short lines each and a playlist *Sleepy Plants*. Found in search, on a shelf on Home, playable like any song. `"describe": false`.

**The checklist: "What this plugin shows".** Each line gets a tick and a time when it last *really* worked, filled by use, so it is also a live test of Mint.

| Ability | Where |
| --- | --- |
| Music: shelf, search, album, artist and playlist pages, sound, quality, licence, pictures, lyrics | Garden Sounds |
| Pages, a page with an item, an entry in the menu | Garden, Plant |
| A page for administrators, checked by Mint | Look after the gardens |
| Every block and every field | spread over the pages; "Garden hours" for the fields |
| Card on Home, tab in now playing with a live bar | |
| Entries in song and album menus | |
| Settings for members and for the server, one of them secret | |
| Events: played, liked, unliked, settings, left | |
| Work at set times | weather, night, bouquet |
| Live updates | a play grows the plant on every open screen |
| Messages | "… is in bloom", "Ada watered your tulip", "Your bouquet is ready" |
| Playing, queueing, a playlist, copying a link, opening other pages | |
| Members' names, only of those who share | Neighbours |
| A second program | painter |
| Own data with backup, own cache | one JSON file for each member, written then renamed |
| Troubles on the Health page | the painter stopping |

**Left out on purpose**, and said in its README:
- `music`, `download` and `video`. Mint uses the first plugin by id for these, so it could take over the server's search and downloads.
- A sign-in in the terminal, which other plugins show.
- `files`, which isn't in this version of Mint.

## 10. A sample, for tests

What a plugin writes (`services/plugin-rs/tests/feature-screen.json`):

```json
{
  "title": "Garden",
  "tint": "art/bed/3f9c.png",
  "more": [{ "label": "Copy a link", "icon": "list", "tap": { "link": "garden" } }],
  "blocks": [
    { "kind": "hero", "kicker": "Song Garden", "title": "Ada’s garden", "text": "12 plants, 3 in bloom", "picture": "art/flower/a1.png",
      "buttons": [{ "label": "Play my garden", "icon": "play", "tone": "main", "tap": { "play": [{ "song": "11111111-1111-4111-8111-111111111111" }] } }] },
    { "kind": "tabs", "tabs": [{ "name": "Garden", "page": "garden" }, { "name": "Flower book", "page": "book" }] },
    { "kind": "scene", "picture": "art/bed/3f9c.png", "ratio": 1.6, "alt": "A bed with two plants under a light rain",
      "spots": [{ "x": 0.2, "y": 0.5, "w": 0.1, "h": 0.3, "label": "Clair de Lune, in bloom", "tap": { "page": "plant", "item": "p42" } }] },
    { "kind": "stats", "stats": [{ "value": "3", "label": "in bloom", "icon": "flower", "tone": "accent" }, { "value": "9", "label": "growing" }] },
    { "kind": "songs", "title": "Thirsty today", "songs": [{ "song": "11111111-1111-4111-8111-111111111111", "note": "Bud" }, { "own": { "type": "song", "id": "rain", "name": "Rain on Leaves", "artist": "The Garden", "duration": 90 } }] },
    { "kind": "progress", "label": "Two more plays until it opens", "value": 0.6 },
    { "kind": "progress", "label": "Finish this song and it grows", "live": { "from": 0.6, "to": 0.8 } },
    { "kind": "bars", "title": "Waterings", "bars": [{ "label": "Mon", "value": 2 }, { "label": "Tue", "value": 5 }] },
    { "kind": "heading", "title": "Flowers", "button": { "label": "Show all", "tap": { "page": "book" } } },
    { "kind": "cards", "as": "shelf", "cards": [{ "title": "Clair de Lune", "text": "Flower", "picture": "art/flower/a1.png", "tap": { "page": "plant", "item": "p42" } }] },
    { "kind": "rows", "rows": [{ "icon": "drop", "title": "Water every day", "switch": { "on": true, "act": "daily" } }, { "title": "Make it rain", "tone": "danger", "tap": { "act": "admin.rain" } }] },
    { "kind": "notice", "tone": "good", "text": "Rain today: every plant got some water." },
    { "kind": "form", "act": "rename", "button": "Save", "fields": [{ "id": "name", "kind": "text", "label": "Name", "max": 40, "needed": true }] },
    { "kind": "buttons", "buttons": [{ "label": "Water", "icon": "drop", "tap": { "act": "water", "with": { "plant": "p42" } } }, { "label": "Dig up", "tone": "danger", "tap": { "act": "dig", "ask": { "title": "Dig it up?", "yes": "Dig up", "danger": true } } }] },
    { "kind": "text", "text": "Plants you leave alone **sleep**. One play wakes them." },
    { "kind": "empty", "icon": "sprout", "title": "Nothing here yet", "text": "Finish any song and something will come up." },
    { "kind": "hologram", "alt": "A block from the future." },
    { "kind": "nonsense" },
    { "kind": "buttons", "buttons": [{ "label": "Bad", "tap": { "web": "javascript:alert(1)" } }] }
  ]
}
```

For a member who isn't an administrator, the server's answer differs like this: `tint`, `picture` and the scene's picture are signed addresses; song 1 is `{"track": …, "note": "Bud"}`, also inside `play`; Rain on Leaves is `{"found": …}`; the row "Make it rain" is gone; `hologram` is a `text`; `nonsense` and the last `buttons` are gone.

## 11. Larger features

Karaoke was a part of Mint before it was a plugin. These are the parts it needed. They are additions, so `contract` is still 1. An older Mint leaves them out, and says in the launcher what the plugin asks for.

```json
"feature": {
  "contract": 1,
  "player": { "voice": { "name": "Sing", "icon": "singer", "perk": "sing" } },
  "perks": [{ "id": "sing", "name": "Turn the singer down and sing yourself", "pitch": "Any song becomes karaoke, with the words on screen.", "without": "Quieter singers are not part of your plan." }],
  "may": ["songs", "server"],
  "gives": ["parts"],
  "needs": [],
  "packs": [{ "id": "demucs", "name": "Demucs", "about": "The model and ONNX Runtime.", "when": { "way": "demucs" },
              "files": [{ "url": "https://…/demucs.onnx", "sha256": "…", "bytes": 165612636, "to": "demucs.onnx" },
                        { "url": "https://…/runtime.tgz", "sha256": "…", "bytes": 13425244, "arch": "x86_64", "to": "lib", "unpack": "tgz", "take": ["lib*.so*"] }] }]
}
```

| Word | Sentence |
| --- | --- |
| `shows:voice` | "Adds a button to the lyrics that turns the singer down." |
| `may:songs` | "Can read the files of songs that members play." |
| `may:server` | "Sees how much room is left on this server." |
| `packs` | "Can download large files for itself, such as models. Mint says first how large they are." |
| `gives:parts` | "Does work for other plugins: parts." |
| `needs:karaoke` | "Works together with another plugin: Karaoke." |

### 11.1 The button that turns the singer down

`player.voice` puts a button under the lyrics, with its name and icon. The slider, the sound, keeping the screen on and full-screen lyrics are Mint's own in every app, because they work inside the player. One plugin can have the button; if there are several, the first by id.

The session says `"voice": {"feature", "name", "icon"}`, or `null` when nobody brings it or the member turned that plugin off. With `null` an app shows nothing about singing, and stops turning the singer down if it was. Without the plugin there is no simple way either: singing is one thing, in one place.

Apps ask Mint for a copy of the song with the singer on channels of their own at `/api/player/sing/{song}`: `GET` looks, `POST` also has it made, `/file` is the sound. These are the addresses from before the plugin, so apps that are already installed go on working. Mint asks the plugin `/v2/feature/voice`:

```json
{ "song": { "id": "…", "title": "…", "artist": "…", "file": "/…/song.flac" }, "want": true, "who": { … }, "server": { "way": "roformer" } }
```

It answers within 5 s with `state`: `none` (the player lowers the voice by itself), `available`, `working`, `ready` with the `file`, or `failed`. `file` in the question is there with `may: ["songs"]`; `file` in the answer has to be in the plugin's own data or cache folder, and Mint sends it. The sound is Ogg Opus with four channels: music left and right, then the singer left and right. A plugin that isn't there, is off or is silent counts as `none`, never as an error.

### 11.2 Perks

`perks` (up to 4) are things that a plan may leave out. They stand beside Mint's own on the plans, with `name` and `pitch` from the plugin; `without` is what a member reads whose plan doesn't have it. `who.perks` in each question says what this member has. `player.voice.perk` is checked by Mint. A call of the plugin's own answers `402` with `{"perk": "sing"}`, and the app offers a plan that has it.

`extra` in `/api/billing`, on the public page and in the admin portal holds them. A plan keeps the perks of a plugin that is away, for when it comes back.

### 11.3 Calls of its own

Any method on `/api/features/{id}/call/{path}` becomes `POST /v2/feature/call/{path}`:

```json
{ "method": "PUT", "path": "songs/3", "query": { "part": "2" }, "body": { … }, "who": { … }, "server": { … }, "app": { … } }
```

A path has plain names only. Paths below `admin/` are for administrators. The answer is JSON, text, a sound (`audio/*`), a picture (png, jpeg, webp) or `application/octet-stream`, and nothing else, so that no page can come from a plugin. For a large file the answer has no body and the header `x-mint-file: <path>`; it must be in the plugin's data or cache folder. Mint then sends it, in pieces if asked (`Range`, `If-Range`), and nothing large goes through the plugin.

| Limit | |
| --- | --- |
| JSON an app sends | 256 KB |
| JSON it gets | 4 MB |
| Until the answer begins | 30 s |
| Files on their way at once | 64 for a plugin, 8 for a member |
| Pieces of files | 1,200 a minute for a member |

`402` with `{"perk"}` offers a plan. `4xx` with `{"error"}` goes to the app as it is. A `401`, a `5xx` or silence becomes `424`, because an app would take a `401` for the end of its own session.

### 11.4 Asking Mint

A plugin with `needs` or any of these words in `may` gets a Unix socket in `MINT_PLUGIN_HOST`: `POST /v1/<question>` with a JSON body. It is a file that only Mint's user can open, and each plugin has its own, so there is no key to keep. It is HTTP, so any language can use it.

| Question | Needs | Body | Answer |
| --- | --- | --- | --- |
| `songs` | `may: ["songs"]` | `{"who", "songs": [ids], "want": ["file", "words", "sound", "art", "closed"]}` | `{"songs": [{"id", "title", "artist", …}]}`, only those that this member may play, with what was wanted: `file`; `words`, the timed lyrics; `bpm`, `camelot` and `energy`; `art`, whether there is a cover. `closed` lists those that are here but not for this member, and `gone` the rest |
| `here` | `may: ["songs"]` | `{"songs": [ids], "playlists": [ids], "members": [who]}`, up to 1,000 each | the same lists, with those that Mint still has. With `who`, only songs that this member can play; `seconds: [60, 900]` also leaves out shorter and longer ones |
| `space` | `may: ["server"]` | `{}` | `{"free", "total", "full"}`, in bytes. `full`: Mint keeps the rest for itself |
| `loved` | `may: ["library"]` | `{"who", "days": 180, "most"}` | `{"songs": [{"id", "liked", "plays"}]}`, what they like or played to the end, not what they blocked |
| `library` | `may: ["library"]` | `{"who", "not": [ids], "random", "seconds", "most"}` | `{"songs": [ids]}`, the newest first or from all over |
| `collection` | `may: ["library"]` | `{"who", "collection": {"kind": "playlist", "id"}}` | `{"songs": [ids]}` of something this member can open |
| `like` | `may: ["library"]` | `{"who", "song"}` | `{"songs": [ids]}` that go with it, as a radio would play them |
| `arrange` | `may: ["library"]` | `{"who", "songs", "size", "vibe", "first"}` | `{"songs": [ids]}`, the ones that go together best, in order. `vibe`: `party`, `smooth`, `build`, `wind` or `keep`. With `flow` (`smooth`, `calm` or `build`) in place of `vibe` it is a short set by energy, tempo and key |
| `find` | `may: ["library"]` | `{"who", "titles": [{"title", "artist"}], "prefer": [ids], "seconds"}` | `{"songs": [{"id", …} or null]}`, in the same order, however they are written |
| `playlists` | `may: ["library"]` | `{"who"}` | `{"playlists": [{"id", "title", "mine", "edit"}]}`. Ask each time: this is what they may see and change |
| `members` | `may: ["library"]` | `{"days"}` | `{"members": [who]}` that use this plugin; with `days` who listened lately |
| `save-playlist` | `may: ["save-playlists"]` | `{"who", "title", "songs"}` | `{"id", "title"}`. Only when the member asked for it |
| `taste` | `may: ["library"]` | `{"who"}` | `{"songs": [{"id", "title", "artist", "liked"}], "total", "heard": [how each song went down], "picks": [artists picked at the start], "not": {"songs", "artists"}}` |
| `new-song` | `may: ["new-songs"]` | `{"who", "artists": [up to 4], "not": [refs]}` | `{"song": {"id", "ref", "title", "artist", "for", "ready"}}` or null: a song of one of these artists that they don't have, on its way as if they had asked for it. Their rights and limits count. Up to 40 s |
| `new-song` | `may: ["new-songs"]` | `{"who", "songs": [ids], "hurry"}` | `{"songs": [{"id", "state"}]}`: `ready`, `coming` or `failed` |
| `dj-settings` | `may: ["dj"]` | `{}` | what an administrator had set up for the DJ while it was a part of Mint, with its keys. Nothing is changed, and the keys belong in no log |
| `mixes` | `may: ["mixes"]` | `{"after"}` | the mixes that Mint kept itself before Mix was a plugin |
| `give/<work>` | `needs: ["karaoke"]` | as that work says | what the other plugin says |

`who` is the word that Mint uses for the member in its own questions. A question that wasn't asked for in `plugin.json` gets `403`.

**To add a question:** a `match` arm in `services/api-rs/src/plugins/feature/host.rs`, which says what it needs in `plugin.json`, with a limit on how much it answers; a word and a sentence in `services/source-rs/src/feature.rs` if it needs a new permission; a line in this table; and a test in `own_tests.rs` for the answer and for the refusal.

### 11.5 Work for another plugin

`gives: ["parts"]` says what a plugin can do for others, `needs: ["karaoke"]` whom it can't do without. Two plugins never talk to each other directly: the one that needs something asks Mint (`give/parts`), and Mint asks the one that gives it (`/v2/feature/give`, up to 60 s). If a needed plugin is missing, the settings of the one that needs it say so.

The work `parts` is a song taken apart into voice, drums, bass and the rest, as Ogg Opus with eight channels:

| `question` | Answer |
| --- | --- |
| `{"do": "state"}` | `{"able": true, "busy": false, "apart": [ids], "never": [ids]}`. `apart` are there, `never` can't be taken apart for now |
| `{"do": "make", "song": {"id", "file"}, "wait": 30}` | `{"state": "working"}`, or `ready` with `file`, `failed`, `full` (no room) or `none` (no model here). It waits up to `wait` seconds; Mint gives up after 60 |

Somebody who sings waits for a minute at most, a mix can wait longer. So the plugin does songs for singers first.

### 11.6 Packs: large files

`packs` (up to 4) are files that don't fit into a plugin, such as a model. A pack belongs to the value of one server setting (`when`). When an administrator has chosen that value, the settings show the pack with its size, and whether this computer can use it; **Download** fetches it. Nothing is ever downloaded without that press, except that a chosen pack whose files changed with an update is fetched anew.

| Field | |
| --- | --- |
| `arch` | `x86_64`, `aarch64` or both, for the pack or one file. Left out: any |
| `card` | an NVIDIA card with at least this `driver` and this `memory` in MB. Without one, Mint says what is missing |
| `files` | each with `url` (https), `sha256`, `bytes` and `to`, its name in the pack |
| `unpack` | `tgz` or `zip`. The files that `take` names (with `*`) and `leave` doesn't go flat into the folder `to` |

They go to `MINT_PLUGIN_PACKS/<pack>`. Every file is checked by its SHA-256. A lost connection is carried on where it stopped. The pack is put in its place when all of it is right, with a file `ready` in it, so a plugin only has to look for `<pack>/ready`. A pack that isn’t chosen any more is removed once the new one is there, and at the latest when Mint starts. Packs aren't in backups, and go with the plugin.

### 11.7 Where a plugin has its folders

| | |
| --- | --- |
| `MINT_PLUGIN_DATA` | in backups |
| `MINT_PLUGIN_CACHE` | not in backups; goes with the plugin |
| `MINT_PLUGIN_PACKS` | only Mint writes there |
| `MINT_PLUGIN_HOST` | the socket to Mint |
| `FFMPEG_PATH` | Mint's FFmpeg |

### 11.8 When a part of Mint becomes a plugin

`services/mint-launcher/src/moved.rs` does it while an update starts. Whether a part was used says a setting (singing) or the database (is there a mix?). Nothing said so for the DJ, so every server that updates gets it. A server that uses the part gets the plugin from Mint's own source, with its settings (`places.first`, which only fills what nobody has set), and its files are moved, not copied. Links stay at the old places, so that going back to the release before still finds everything; they go two releases later. If the plugin can't be installed, the update fails and is undone: a server never loses a part that it uses. A server that never used the part, and a new one, doesn't get the plugin.

Mint's own source is added by nobody's hand and asked for nothing else. Its address is `OFFICIAL` in `sources.rs`; `MINT_OFFICIAL_SOURCE="ADDRESS KEY"` puts another in its place for trials.

## 12. Pages of a plugin's own

The blocks of section 6 are enough for most plugins. A studio isn't made of blocks. A page with `app` is drawn by the plugin's own code, in a sealed frame. Mix was a part of Mint before and is the model. All of this is in `contract` 1 too; a Mint that doesn't know it leaves such a page out.

```json
"feature": {
  "contract": 1, "icon": "disc",
  "pages": [{ "id": "mix", "name": "Mix", "menu": "main", "app": "index.html" }],
  "actions": [{ "id": "mix", "name": "Mix it", "on": ["album", "artist", "playlist", "queue"], "opens": "mix" }],
  "shelf": true, "dj": true,
  "may": ["songs", "library", "save-playlists"]
}
```

| Word | Sentence |
| --- | --- |
| `shows:app` | "Has pages with code of its own, which can play sound. They run sealed off from the rest of Mint." |
| `shows:shelf` | "Adds … cards on playlists." |
| `shows:companion` | "Keeps a small companion on the screen, beside the player." |
| `dj` | "Plays a set of its own when somebody asks for the DJ." |
| `may:library` | "Sees which playlists members have, what they like and what they play. It learns nothing from private sessions." |
| `may:save-playlists` | "Can save playlists for members when they ask for it." |

### 12.1 The files

They are in the folder `web` of the package, beside `plugin.json`, and are signed with it. `app` names an HTML file there. Only kinds that a page needs are served (`services/source-rs/src/web.rs`), under an address that changes with them: `/api/features/{id}/app/{key}/…`. They are the same for everybody, so there is nobody to ask for. `..`, links that lead out and hidden files are not there.

### 12.2 The seal

The frame is `<iframe sandbox="allow-scripts allow-forms">` and never gets `allow-same-origin`. So it has an origin of its own: no cookies, no storage, nothing of Mint's page. Mint's answer also carries the policy `sandbox allow-scripts allow-forms; default-src 'none'`, which says so again when somebody opens the address by itself. The policy lets the page load its own files, Mint's stylesheets, and its own sound through Mint. It can't reach the internet, any other address of Mint, or another plugin, and can't open windows or frames. A form's `submit` event works, but a form can't be sent anywhere.

`GET /api/features/{id}/open` gives a page a beginning for the addresses of its sound and pictures, `/api/features/{id}/open/{token}/…`. They lead to the plugin's own calls, for reading only, with the rights of the member who opened the page. A token lasts two hours and ends with the session; Mint brings a new one in time.

Mint's page checks everything that comes out of the frame (`packages/client/src/app-page.ts`): each message has a known name, every text and list a limit, every id its form. What isn't known is ignored.

### 12.3 What the two say

When the frame has loaded, Mint's page sends it one end of a `MessageChannel`. Nobody else can have it. `packages/client/src/plugin-kit.ts` is the frame's side, in one file to copy into a plugin. Its types say exactly what there is. `APP_PAGE` is the version, 1. Mint keeps speaking every version it ever spoke.

| The page can | |
| --- | --- |
| `call`, `fetch`, `media` | ask its own program, and get its sound |
| `go`, `open` | move between its pages, open one of Mint's |
| `playing` | say what it plays. Mint pauses its player, shows this in its place, and puts it on the lock screen |
| `play` | have Mint play songs |
| `toast`, `confirm`, `menu`, `add`, `copy`, `save`, `assistant` | use Mint's own messages, questions and menus |
| `songs`, `playlists`, `liked`, `like`, `cover`, `words` | with `may: ["library"]`, what this member sees in Mint anyway |
| `wash`, `keep` | colour Mint's page, remember something on this device |

| Mint asks the page | |
| --- | --- |
| `go`, `tap` | show a page; take what somebody tapped an entry on |
| `act` | play, pause, next, seek, volume, from the bar, the lock screen and the keyboard |
| `dj`, `duck` | a set for the DJ, and quieter while it speaks |
| `shown`, `back`, `look` | whether it is seen, the way back of a phone, a new theme |

The frame wears Mint's stylesheets and the theme, and gets them again when either changes. It is as large as the window, so that dialogs cover everything; `--app-top`, `--app-left`, `--app-width` and `--app-height` say where the page is in it. It lives on while other pages show, so its sound goes on.

A browser may want a tap before a frame makes sound. Chrome and Firefox count one on Mint's page. Safari counts only one inside the frame: the first sound that starts from a menu of Mint's waits there for a press on play.

### 12.4 Places

- `"menu": "main"` puts a page with an `app` between Search and Your Library. A theme can name it by its id.
- `actions` with `opens` go to that page with what was tapped, also on `artist`, `playlist` (and Liked Songs) and `queue`. Not in a Jam, where everybody hears one queue.
- `"shelf": true` puts cards above the songs of a playlist. Mint asks the own call `shelf/playlist/{id}` for `{"title", "cards": [{"id", "title", "text", "at", "colors", "songs", "kept", "busy", "page", "item"}]}`.
- `"artist": true` puts blocks on the page of an artist, above "Fans also like", in every app. `POST /v2/feature/artist` with `{"artist": {"name"}}` waits 8 s for `{"blocks": [], "colors"?}`. Artists come from the library, from catalogs or from both, so only the name is told. The apps ask at `GET /api/features/{id}/artist?name=`, show nothing while they wait, and nothing at all for an empty answer or a trouble. An `act` from there has `"place": "artist"`, and `changed` may say `artist`. Since Mint 3.10. People read: "Adds a part to the pages of artists. It learns whose page a member opens."
- `"companion": true` keeps a small creature made of letters beside the player, on every page and in every app. `POST /v2/feature/companion` with `{"song": Song | null}`, the one that plays now (only with `hears: played`, never in a private session, since Mint 3.16), waits 4 s for `{"companion": Companion}`, or `null` while this member has none there. The apps ask at `GET /api/features/{id}/companion` and again when another song starts or `changed` says `companion`. People can move it, it makes room on the plugin's own pages, and it stands still for those who asked for less motion. One plugin has it; if there are several, the first by id. An `act` from there has `"place": "companion"`, and its `say` goes into the creature's bubble. The same `Companion` can stand on a page, as `{"kind": "companion", "companion": Companion}`. Since Mint 3.12. People read: "Keeps a small companion on the screen, beside the player."

  ```ts
  type Companion = { name: string /* ≤40 */; about?: string /* ≤200, also for screen readers */; color?: string;
                     frames: string[] /* ≤8, each ≤8 lines of ≤24 letters, shown in turn */; dance?: string[] /* while music plays */; beat?: number /* ms for a frame of it, 200 to 2000 */; happy?: string[] /* after a tap */; held?: string[] /* while somebody drags it */;
                     acts?: { frames: string[] /* ≤16 */; pace?: number; step?: number /* letters it walks for each, ≤3 */ }[] /* ≤12, one now and then while it rests */;
                     pace?: number /* ms for a frame, 250 to 5000 */; say?: { id: string; text: string /* ≤140 */; button?: Button } /* said once for each id */;
                     tap?: Tap; buttons?: Button[] /* ≤2, in the bubble after a tap */ };
  ```
- `"dj": true`: see `dj` above. One plugin has it; if there are several, the first by id.

### 12.5 On the phone and on Windows

The apps open Mint's web page with the same frame in it, in a browser view of their own (`apps/mobile/src/features/apps`). `GET /api/app-auth/studio?to=/app/plugin/{id}/{page}` turns the app's token into that page's session cookie, and leads to pages of plugins only. Without `to` it is `/app/mix`, for apps from when that was the only one. The two sides talk through `bridge.ts` and `apps/web/src/browser/features/in-app.tsx`.

The page makes the sound. While the phone is locked, a silent player of the app plays the same file along, which keeps the app going and has the lock screen. For that, `playing` needs `file`.

On the phone these entries are in the menus of songs, on playlists and Liked Songs, and in the queue.

## 13. Somebody who hosts the music

A plugin can take over what plays: sets of songs, with a word before each of them, and an ear for wishes. The DJ was a part of Mint before and is the model. All of this is in `contract` 1; a Mint that doesn't know it leaves it out.

```json
"feature": {
  "contract": 1, "colors": ["#0b58b8", "#0bb38a"],
  "player": { "host": {
    "name": "DJ",
    "card": { "kicker": "Your DJ", "title": "Play me something", "text": "A mix made from what you love" },
    "voices": { "app": "voice.html", "from": "https://models.example/voice/" }
  } },
  "may": ["library", "new-songs"], "uses": ["mix"]
}
```

| Field | |
| --- | --- |
| `name` | up to 20 characters, where Mint names it: its button, its screen, "Talk to the DJ" |
| `colors` | of the card on Home; the screen is in shades of the first |
| `card` | on Home, up to 60, 60 and 120 characters. Left out: no card |
| `voices` | a page in `web` that speaks in browsers (13.4), and the one address that it needs files from |
| `uses` | plugins it makes use of when they are there, and does without when they aren't |

| Word | Sentence |
| --- | --- |
| `hosts` | "Hosts the music: it chooses songs for members and talks between them, on every device. It learns how each song went down." |
| `may:new-songs` | "Can ask for new songs in a member’s name, as if they had pressed the button." |
| `may:dj` | "Takes over the settings of the DJ that was a part of Mint, with the keys of its voice and its writer." |
| `uses:<id>` | "Makes use of another plugin if it is there: Mix." |
| `voices:<host>` | "Browsers can download a voice for it from models.example. It speaks there and nothing is sent away." |

One plugin has the place; if there are several, the first by id. The session says `"host": {"feature", "name", "colors", "card", "voices", "sets"}`, or null. `sets` is a plugin of `uses` with `"dj": true` that this member uses.

### 13.1 Who does what

| Mint | The plugin |
| --- | --- |
| Plays, queues the next set in time, speaks the line with the music lowered, goes on behind a locked screen, stops for a sleep timer or when somebody plays something else | Knows the member's taste, chooses the songs, writes the lines, has the people with their voices |

What has to happen between two songs is never in a page or a frame, which phones stop when they are locked. It is in `packages/client/src/host.ts`, the same for both apps, and only the reports of the player drive it. It knows nothing about taste. The screens around it are Mint's, so they follow the themes: `apps/web/src/components/app/host` and `apps/mobile/src/features/host`.

### 13.2 What Mint asks

An app asks `POST /api/features/{id}/host`, and the plugin gets `POST /v2/feature/host` with `{"who", "ask": {…}}` (20 s). Every question has `do`, `session` (a player that is on), `who` (the person somebody chose) and `offset` (minutes from UTC where they are).

| `do` | Also has | Answer |
| --- | --- | --- |
| `hello` | `before`: once, what the device remembered while the DJ was a part of Mint | `{"people": […], "chips": [{"id", "label"}]}`. A chip is a wish to tap |
| `set` | see below | `{"set", "chips"}`, or `{"soon", "message"}` |
| `line` | `set`, `speak` | `{"say", "sound"}`, a better line for this set, while the one before still plays |
| `heard` | `heard` | `{}` |
| `reserve` | `songs`: up to 1,000 that are on this phone | `{"sets": […]}`, see 13.3 |
| `mix` | `title`, `songs`, `speak` | `{"say", "sound"}`, over the start of a set of another plugin |
| `preview` | | `{"say", "sound"}`, how this person sounds |

**People** are `{"id", "name", "title", "label", "group", "about", "asks", "hint", "voice"}`: "Nell", "DJ Nell", "Nell (UK)", the heading in the list, a sentence about them, what they say above the field for wishes, and what is in it. `voice` is `{"language", "accents", "listen", "rate", "pitch", "female", "own"}`. Devices choose one of their voices by it; `own` is a name that the plugin's page for voices knows.

**A set** is asked for with `why` (`opening`, `pivot`, `request`, `shift` after two early skips, or `next`), `text` or `chip` for a wish, `not` (songs that are on or coming), `left` (seconds of music until it is needed), `on` (`{"id", "about"}` of the set before), `playing`, `speak`, and `heard`. `fill` says that a wish with few matches should be filled up with others.

The answer's `set` is `{"id", "name", "songs": [up to 25 ids], "say", "sound", "writing", "about"}`. Mint puts the songs in whole, and only those that this member can play. `about` is the plugin's own note, which comes back with every later question about the set. With `writing`, Mint asks for `line` until the set begins. Without a set, `soon` says that music is on its way, and Mint asks again; `message` is shown.

**What was heard** comes as a list: `{"what": "begun", "set", "about", "name", "songs", "at"}`, and for one song `{"what": "out" | "left" | "liked" | "unliked", "song", "set", "about", "ms"}`. It stays on the device until the plugin has it. Nothing comes out of a private session.

`sound` is the address of the line below the plugin's own calls (`say/…`), as MP3. Mint gets it while the music before it plays. Without it, or when it doesn't come, the plugin's page for voices speaks in a browser, and then the device's own voice.

### 13.3 Without a connection

A phone that has downloads asks for a `reserve` when it is online: sets out of those songs, `{"id", "name", "songs", "fits": [words that ask for it], "lines": [{"text", "why", "from", "to"}], "about"}`. A line can be for some reasons and for hours of the day. The phone asks again when the downloads or the chosen person changed, at most once a day otherwise. Offline it plays the sets that were on longest ago, with their lines in its own voice, and a wish gets the set whose `fits` it names. When it has played all of them, they come again; a phone without a reserve plays its downloads in any order. What was heard goes to the plugin afterwards.

### 13.4 A voice in the browser

`voices.app` is a hidden page in a sealed frame (12.2), with the one difference that it can't send forms. It has its line to Mint from `packages/client/src/voice-kit.ts`, a file to copy:

```ts
import { openVoices } from "./voice-kit";

openVoices({
  load: async (file) => { model = await read(await file("https://models.example/voice/model.onnx")); },
  say: async (text, voice) => ({ samples, rate }),
});
```

It gets text and gives back sound, one channel, which Mint plays. It starts only when somebody opens the host and a person has a voice of its `own`. `file` has Mint's page fetch a file below `from`, and no other; it is kept in the browser. Mint's page may only reach itself and `huggingface.co`, so `from` is there. A worker runs from a blob, as a plain one that imports the rest: Chromium starts no module worker in a sealed frame.

### 13.5 In a Jam

Everybody hears one queue. On the phone one set goes in when somebody asks, and the host doesn't go on by itself. On the web it goes on, with sets of songs.
