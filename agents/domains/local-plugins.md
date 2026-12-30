# Plugins that run on the server (`local-plugins`)

A plugin is a web service, or a program of its own that Mint speaks to over `127.0.0.1`. No plugin lives in this repository, and nothing here may link, name or point at the code of one; `npm run check:core` looks for that. What both sides need (the answers of any source, types, errors, client, server side, a fake one for tests) is in `services/plugin-rs`. A new source only needs `catalog`; `music`, `download` and `video` are Mint's own catalog and downloads, by ids of 11 characters.

A plugin that is down, slow or talks nonsense is a failure that may pass, never "no such song" and never an empty list. Dropping a request stops the work in the plugin.

Programs are installed from signed sources, plain files at any https address or in a folder: `sources.rs` (addresses, keys, lists), `installs.rs` (install, update, undo) and `source_build.rs` (the maker's side) in `services/mint-launcher/src`. Only the launcher can do that, never the browser. An address can hold a password: never log it, print it or pass it as an argument. Ask sources and fetch packages without the operations lock, which keeps the supervisor from restarting anything; put them in place with it.

The source of the free music plugin and its key are constants in `sources.rs`. `starter.rs` installs it on a new Mint only: never on one from before, and never again once it was removed. Tests must not contact it: unit tests know none, anything that runs the launcher sets `MINT_FREE_MUSIC_SOURCE=off` (or `ADDRESS KEY` for a trial).

The launcher starts plugins before mintd and writes `run/plugins.json` (`services/mint-launcher/src/plugins.rs`). mintd reads that file once, so port and token stay while mintd runs; if another program took the port, the plugin moves and mintd restarts. `run/<service>.started` keeps what each read at its start: that is how a plugin gets new settings together with mintd. A plugin that doesn't start fails an update, but at other times Mint runs without it. A setting a plugin needs must be in `SETTINGS` there; keys and passwords stay out. Releases from before brought plugins in `releases/<sha>/plugins/`; those are only still run after a rollback.

`link` connects Mint with other apps ([docs/link-plugins.md](../../docs/link-plugins.md)). `services/link-rs` is what all Apothecary apps have of it, copied from outside: never change it here. What Mint offers there is `offers()` in `services/source-rs/src/link.rs`, for the launcher, which tells people what they agree to, and for the server, which does it in `services/api-rs/src/linked`. Whatever does something notes it with `happened::note` within its transaction, so it is told once it is kept; `linked/told.rs` puts the event together and leaves out what its member keeps to themselves. A new event or act needs its entry in `offers()`, its line in the guide and a test in `linked/tests.rs`.

<!-- agents:generated:start — do not edit below; run `npm run agents:sync` -->

## Generated map

- **Scope:** The contract Mint shares with its plugins, on the web and as programs on the server.
- **Read before editing:** [docs/plugins.md](../../docs/plugins.md), [docs/writing-plugins.md](../../docs/writing-plugins.md), [docs/link-plugins.md](../../docs/link-plugins.md), [services/plugin-rs/README.md](../../services/plugin-rs/README.md), [services/source-rs/README.md](../../services/source-rs/README.md).
- **Imports from:** none
- **Imported by:** none
- **Live detail:** `npm run agents -- map local-plugins` (exports, line counts, cross-domain import edges).

### Owned files (42)

- `services/link-rs/` `Cargo.toml`, `LICENSE`, `README.md`
- `services/link-rs/src/` `fake.rs`, `host.rs`, `keep.rs`, `lib.rs`, `wire.rs`
- `services/link-rs/tests/` `link.rs`
- `services/plugin-rs/` `.gitignore`, `Cargo.lock`, `Cargo.toml`, `README.md`
- `services/plugin-rs/src/` `catalog.rs`, `download.rs`, `fake.rs`, `feature.rs`, `files.rs`, `frames.rs`, `import.rs`, `lib.rs`, `local.rs`, `music.rs`, `server.rs`, `wire.rs`
- `services/plugin-rs/tests/` `contract.rs`, `feature-screen.json`
- `services/source-rs/` `.gitignore`, `Cargo.lock`, `Cargo.toml`, `README.md`
- `services/source-rs/src/` `address.rs`, `feature.rs`, `import.rs`, `lib.rs`, `link.rs`, `list.rs`, `manifest.rs`, `package.rs`, `packs.rs`, `store.rs`
- `services/source-rs/tests/` `feature-manifest.json`

### Validate

No owned automated tests; add focused tests with behavior changes.

```bash
cargo test --manifest-path services/link-rs/Cargo.toml
cargo test --locked --manifest-path services/plugin-rs/Cargo.toml
cargo test --locked --manifest-path services/source-rs/Cargo.toml
npm run check:core
```

<!-- agents:generated:end -->
