# `link`, version 1: the part of the plugin system that is the same in every app

Every Apothecary app has plugins, and each has parts of its own: a check in Nettle, a block in Squash, a feature in Mint. This part is the same everywhere. A plugin with `link` **hears** what happens in an app and **does** things in it, and needs to know nothing else about the app than what the app tells it. Vine is made of it: it is installed as a plugin in several apps and connects them. Any other plugin can use `link` as well, and an app with it needs neither Vine nor Stem nor another app.

This folder is the app's side in Rust and is a **copy**: it is the same in every app and comes from Vine's `services/link-rs`. Change it there, then run Vine's `scripts/share-link.sh`. If you can't open Vine's repository, tell this app's what is wrong.

## Rules

- **The app always opens the connection.** The plugin only answers. So an app needs no open port for it, and it works from inside a sandbox and from behind a router.
- **Only programs** that were installed from a signed source on the server can have `link`, no plugins on the web. Who hears everything stays on the server.
- **What counts is the signed `plugin.json`** that somebody agreed to, not what the program says later. An update that asks for more waits for somebody's yes.
- **An act for a person is done with exactly that person's rights**, through the same checks as when they do it themselves. An act without a person never shows or changes what belongs to one person.
- **A person is found by `sub`** (who they are at Stem) if the app knows it, and by `email` only if the app knows that the address is theirs: it was confirmed, or an administrator wrote it down. If two could be meant, it is nobody. Otherwise anybody could sign up with somebody else's address and get what is meant for them.
- **No secret is ever in an event or an answer**: no password, token, key, sign-in link or content of something sealed.
- What a plugin caused says so (`cause`), so that nothing goes round in circles.

## `plugin.json` and `manifest.json`

```json
{ "does": ["link"], "link": { "version": 1, "hears": ["incident.*"], "acts": ["incident.note"] } }
```

In Lavender `does` is called `resources`. A name is a whole one, a beginning with `.*`, or `*` for everything. What people read before they agree is made of it: `Asks::sentences`.

## Four questions

All are `POST` with JSON below the plugin's `/v1/` (Mint: `/v2/`), with the token and the header of the app's own plugin protocol. `200` is an answer. Everything else, and silence, is a plugin out of order: the app says hello again, after a pause that grows from ¼ second to a minute. A question or answer has at most 512 KiB.

### `link/hello`

At the start, and whenever the plugin was away or its `epoch` changed.

```json
{ "link": 1, "app": { "id": "nettle", "name": "Nettle", "version": "1.4.0", "address": "https://nettle.example.org" },
  "events": [{ "id": "incident.opened", "name": "An incident opened", "about": "…", "data": [{ "id": "ref", "label": "Its number" }] }],
  "acts": [{ "id": "incident.note", "name": "Add a note to an incident", "who": "person", "reads": false,
             "fields": [{ "id": "incident", "label": "Incident", "kind": "choice", "from": "incident.list", "optional": false }],
             "gives": [{ "id": "id", "label": "The note" }] }] }
```

→ `{ "link": 1, "epoch": "…" }`, another `epoch` after every start of the plugin. `events` and `acts` are only those that it asked for.

- `who`: `app` (in the app's own name), `person` (`for` is needed) or `either`.
- `reads`: it changes nothing. One that lists things is called `….list` and answers `{ "items": [{ "id", "title", "text"?, "link"? }] }`.
- `kind` of a field: `text`, `long` (Markdown), `number`, `switch`, `choice` (with `options`, or `from` an act that lists them), `time` (RFC 3339), `date`, `link` (`https`, or `http` for apps without a public address), `person`, `people`. Also `help`, `default`, `optional`.

What only a newer app knows can still be read: a `kind` counts as `text`, a `who` as `person`, a `code` as `broken`, and everything else is ignored.

### `link/events`

`{ "events": [Event] }`, at most 50, in order. → `{}`

```json
{ "id": "…", "event": "incident.opened", "at": 1798617600000, "title": "Shop is down", "text": "No answer for 3 minutes",
  "link": "https://nettle.example.org/incidents/7", "by": { "sub": "…", "email": "ada@example.org", "name": "Ada" }, "people": [],
  "item": { "kind": "incident", "id": "7" }, "data": { "ref": 7 }, "cause": "…" }
```

`title`, `text` (Markdown) and `link` make sense to somebody who doesn't know the app. **At least once:** remember the last 1,000 ids. What wasn't taken waits for 7 days, at most 10,000 of them, also while the app is off. `title` has at most 200 letters, `text` 4,000, `people` 50 entries and `data` 32 KiB: if there is more, its largest values are left out and `"cut": true` is in it.

### `link/calls`

`{ "epoch": "…", "after": 0, "wait": 25 }` → `{ "epoch": "…", "calls": [Call] }` as soon as there is something newer than `after`, or with none after `wait` seconds.

```json
{ "n": 1, "id": "…", "act": "incident.note", "input": { "incident": "7", "text": "We're on it" }, "for": { "email": "ada@example.org" } }
```

`n` counts from 1 in each `epoch`, and what is given out has to be above `after`. Give a call out again until its end was told. `for` is a person or an email address alone; one that names nobody ends with `nobody`, and a call that makes no sense with `wrong`. Those after it are done all the same. **At most once:** the same `id` is the same work, also after the app or the plugin was started again; then only its end is told again. Up to 4 calls are done at the same time, in no order, so wait for one before the next that needs it. What an act answers has at most 128 KiB.

### `link/done`

`{ "done": [{ "id": "…", "ok": true, "output": { … } }] }` or `{ "id": "…", "ok": false, "code": "refused", "error": "A sentence for people" }` → `{}`. It can come twice.

| `code` | |
| --- | --- |
| `not_asked` | the plugin didn't ask for this when it was installed |
| `missing` | no such act or thing, or this person can't see it |
| `wrong` | the input is wrong |
| `nobody` | nobody here is that person |
| `refused` | this person, or the app as it is set up, doesn't allow it |
| `later` | not now; the same can work later, with a new `id` |
| `unsure` | the app stopped in the middle or took over a minute. Never repeat it blindly |
| `broken` | the app made a mistake |

## `GET /.well-known/apothecary.json`

`{ "apothecary": 1, "app": "nettle", "name": "Nettle", "link": 1 }`, for anybody, from the app itself. It says no version of the app.

## In an app

```rust
let link = Link::start(Options { app, offers: offers(), folder: run.join("link"), header: ("x-nettle-plugin-protocol", "1") }, NettleHost(state))?;
link.emit(Event::new("incident.opened", "Shop is down").link(…).data("ref", 7)); // after the commit
```

- `offers()` names everything once. A test calls `offers().check()`.
- `Host::programs` lists the plugins that are on: `Program::read` takes them from the launcher's file, whose entries need `link` from the installed `plugin.json`.
- `Host::act` does it. The input was checked against the fields already, and `call.plugin` and `call.plugin_name` say who asks.
- What an act makes happen has its call as `cause` by itself, as long as `emit` is called in the same task. An app that writes down what happened and tells it later has to write down `Link::cause()` too and set `event.cause`; for work in another task there is `Link::caused`.
- Every plugin that asked for an event gets it. An app in which not all of them may hear the same (Melon and Squash, where a plugin is on in some workspaces only) has one `Link` per plugin, all in the same folder. `Link::stop` ends one.
- `Link::status` is for the plugin's card. A trouble stays there until the same thing works again. `Link::quiet()` is for tests. The feature `fake` has a plugin for tests that talks HTTP.
- `folder` has two files per plugin, `<id>.events` and `<id>.calls`. They go 30 days after the plugin did. **Delete both when a plugin of another maker gets the id**, before it runs: a `Link` that is running notices, and forgets what it had for the one before.
