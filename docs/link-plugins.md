# Plugins that link Mint with other apps

A plugin can hear what happens in Mint, and do things in it for a member: pause the music while a meeting goes on, make a playlist from the songs in a note, say in a chat that a new release is out. This part is called `link`, and it is the same in all apps of [the Apothecary](https://apothecary.sh), a family of apps that each run on your own server, so one plugin can run in several of them and connect them. Mint needs none of the other apps for it, and nothing here needs Mint to be reached from outside.

What Mint and the plugin say to each other is in [`services/link-rs/README.md`](../services/link-rs/README.md): `link/hello`, `link/events`, `link/calls` and `link/done`. **In Mint they are below `/v2/`**, with the header `x-mint-plugin-protocol: 2`, like everything else [a program as a plugin](writing-plugins.md#a-program-as-a-plugin) is asked. This page has what Mint offers there.

## `plugin.json`

```json
{
  "id": "quiet-meetings",
  "name": "Quiet meetings",
  "version": "1.0.0",
  "maker": "Ada",
  "description": "Pauses your music while you are in a meeting.",
  "protocol": 2,
  "does": ["link"],
  "runs_for": ["plugins"],
  "program": "quiet-meetings",
  "link": { "version": 1, "hears": ["member.joined"], "acts": ["player.pause", "player.resume"] }
}
```

`link` can stand alone in `does` or beside anything else, such as `feature` or `catalog`. A name in `hears` and `acts` is a whole one, a beginning with `.*` (`playlist.*`), or `*` for everything. Ask only for what you need: people read all of it before they install the plugin, and an update that asks for more is not installed by itself.

- **Only programs on the server** can have it. A plugin on the web with `link` can't be added.
- **It belongs to the whole server.** A member can't turn it off for themselves; an administrator can, with the plugin's switch under **Admin portal → Plugins**. While it is off, Mint tells it nothing and does nothing for it. What happens meanwhile isn't told later. The card there also says what the plugin hears and does, and what is wrong between it and Mint. A plugin that finds songs for Mint's own catalog (`music`, `download`, `video`) or only does `import` has no switch: such a one is removed in the launcher.
- It gets `MINT_PLUGIN_DATA`, a folder for its data that is part of backups, and `MINT_PLUGIN_CACHE`.
- What it hasn't heard yet waits in `run/link` for 7 days. A plugin with the same id from another maker gets none of it.
- A Mint from before `link` installs such a plugin and runs it, but never speaks `link` with it. It first says "Wants something this Mint doesn’t know yet: link."

## Who somebody is

A plugin names a person by `sub`, who they are at [Stem](stem.md), or by `email`. Mint goes by these rules, in this order:

1. The account that is connected with that `sub`. Then the address doesn't count.
2. The account with that address, if Mint knows that it is theirs: an administrator let them in by hand after they asked for an account, or they are an administrator themselves. Not if somebody typed it when they signed up on their own or with an invite, as nobody has checked it then. Not if that account belongs to another `sub` either. Mint can't tell this for one case from before it had `link`: somebody who had asked for an account and then came in with an invite looks as if an administrator had let them in.
3. Otherwise it is nobody. The same goes for accounts that are waiting, declined or switched off.

In events, people have `sub` if their account is connected, `name`, and `email` only if Mint knows that it is theirs. Members who came in with an invite can connect their account with Stem under **Settings → Account**.

## Events

| Event | When | `data` |
| --- | --- | --- |
| `song.played` | Somebody heard at least half of a song, or four minutes | `song` (its id), `title`, `artist`, `album`, `seconds` they listened, `completed` |
| `song.liked` | Somebody liked a song | `song`, `title`, `artist`, `album` |
| `playlist.created` | Somebody made a playlist, or a plugin did for them | `playlist` (its id), `title`, `songs` (how many), `description`, `public` |
| `playlist.shared` | The owner invited somebody; `people` has them | `playlist`, `title`, `songs` |
| `playlist.extended` | Somebody added songs to a playlist; `people` has the others who have it | `playlist`, `title`, `songs`, `added` (how many), `names` (the first five, one a line), `public` |
| `release.appeared` | A followed artist released something; `people` has the followers | `album` (its id), `title`, `artist`, `kind` (`Album`, `Single` or `EP`), `year` |
| `mix.ready` | "New for you" is ready, once a week for each member; `people` has the member | `week` (its Monday), `songs` (how many), `names` (the first five, one a line) |
| `member.joined` | An account can be used from now on; `people` has the member | `member` (their id), `name` |
| `member.asked` | Somebody waits for an administrator; `people` has the administrators | `name`, `address` (as they typed it; nobody has checked it), `note` |

- **What people listen to is theirs.** `song.played` and `song.liked` are only told of members who chose **Show what I’m playing** in Settings, which is off until they turn it on, and never in a private session. Files that a member brought themselves are never named.
- `title`, `text` and `link` of each event can be shown to people as they are, and `by` is who did it.
- **A playlist with `public: false` is only for the people in the event**, `by` and `people`. Don't show it to others. `songs` is missing for a playlist that fills itself.
- Playlists and songs that an [import](imports.md) brings over are not told, as they can be thousands, and neither are the top songs of the year that Mint puts together for everybody.
- `cause` is the `id` of the call that made it happen, if a plugin did. Pass such an event over if the call was yours, or two apps keep answering each other.
- An event may come twice. Go by its `id`.
- No event has a password, a key, an invite or a link that lets somebody in.

## Acts

All of them are done for a member (`"who": "person"`), with a session of that member that ends with the act, through the same addresses as Mint's own apps. So the member can do no more through a plugin than by themselves: what their [plan](billing.md) leaves out stays out, and songs that aren't for them aren't found.

| Act | What it does | Fields | Gives |
| --- | --- | --- | --- |
| `player.now` | What is playing, on the device that plays or was used last | – | `playing`, `song`, `title`, `artist`, `album`, `link`, `device`, `position`, `seconds` |
| `player.pause` | Pauses the music. It is fine if nothing plays | – | `paused` (whether there was something to pause), `title`, `artist`, `device` |
| `player.resume` | Goes on where a plugin paused it | `always` (switch, optional): also if no plugin paused it | `playing`, `title`, `artist`, `device` |
| `song.play` | Plays a song | `song` (text): `Artist – Title` or only the title; `queue` (switch, optional): after the song that plays now | `song`, `title`, `artist`, `link`, `device` |
| `playlist.list` | Their own playlists and those they share, the newest first | – | `items` with `id`, `title`, `link`, and `text` where there is something to say |
| `playlist.play` | Plays a playlist | `playlist` (from `playlist.list`), `shuffle` (switch, optional) | `title`, `songs`, `link`, `device` |
| `playlist.create` | Makes a playlist | `title` (text), `songs` (long, optional): one a line, as `Artist – Title`; `description` (text, optional), `private` (switch, optional) | `playlist`, `title`, `link`, `added`, `missing` |
| `playlist.add` | Adds songs to a playlist that they may change | `playlist` (from `playlist.list`), `songs` (long) | `playlist`, `title`, `link`, `added`, `missing` |

- **Pause and go on.** When a meeting begins, `player.pause`; when it ends, `player.resume`. Mint remembers for 12 hours where a plugin paused something, and only goes on if the player still stands there. So music that wasn't playing before never starts, and neither does music that the member has gone back to and stopped since. When Mint itself starts again, it has forgotten, and `player.resume` then does nothing.
- **Playing needs an open player.** Mint has to be open on some device of the member. If none is, or it doesn't answer in time, the refusal is `later`. Browsers only play after the member has pressed something on the page once; until then the answer says so.
- **A private session stays private**, also here: `player.now` then only says whether something plays, and `player.pause` and `player.resume` don't say what it was or where.
- **Songs are matched with the library**, however they are written: capitals, accents and "(feat. …)" make no difference, and the artist can come after the title. A song that isn't in Mint is in `missing`, and nothing is downloaded for it. A list has up to 500 lines. `playlist.add` passes over songs that are in the playlist already.
- A song or playlist that the member can't open is `missing`; one they may listen to but not change is `refused`.

## `GET /.well-known/apothecary.json`

Says `{ "apothecary": 1, "app": "mint", "name": "Mint", "link": 1 }` to anybody, also without an account, and nothing else.

## Trying it

[Make a source](writing-plugins.md#making-a-source) in a folder and install the plugin from there. The launcher starts it together with Mint, and `mint logs <id>` shows what it prints. In Rust, `services/link-rs` has the types, and with the feature `fake` a made-up plugin for tests; `services/api-rs/src/linked/tests.rs` shows every event and act of Mint with it.
