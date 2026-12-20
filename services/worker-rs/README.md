# mint-worker

A small program with which volunteers help a Mint server: it analyses songs, and it
fetches them with plugins that the volunteer chooses. The server stays in charge; the
worker only looks, fetches or computes and sends the result back, with a token of its own.
Your Mint admin creates the worker under Admin → Workers and gives you an invite code
(`mintw1.…`).

## Run it

**One-liner** (installs to `~/.mint-worker`, or `%LOCALAPPDATA%\MintWorker`, and starts at login):

```sh
curl -fsSL https://YOUR-SERVER/install.sh | MINT_INVITE=mintw1.… sh
```
```powershell
$env:MINT_INVITE='mintw1.…'; irm https://YOUR-SERVER/install.ps1 | iex
```

**Double-click the exe** (download `mint-worker-<target>` from your server's
`/api/agent/v1/download/<target>`; targets: `linux-x86_64`, `linux-aarch64`,
`macos-x86_64`, `macos-aarch64`, `windows-x86_64.exe`). It asks for the invite
code once, saves it, and starts working. The window stays open.

The server sends people to the programs of the newest release. To hand out your own, set `MINT_WORKER_DIST` in the
server's `config/mint.env` to a trusted directory holding the named worker
binaries, then restart Mint. There is no ready Docker image; if you publish one, name it in
`MINT_WORKER_IMAGE` and invites show its command.

## Plugins

Without a plugin the worker only helps with analysis. Plugins come from the same signed
sources as those of a Mint server, and you install them yourself:

```sh
mint-worker plugins add https://example.org/plugins   # shows the source and its key, then asks
mint-worker plugins                                   # what is installed, and what there is
mint-worker plugins install ID
mint-worker plugins update [ID]                       # or `update --auto on`
mint-worker plugins remove ID
```

A server can only suggest plugins, which `mint-worker plugins` then shows. It can't install any.

A plugin is a program that runs with your rights, so only install what you trust. It listens
on 127.0.0.1, answers only to the worker, and ends with it.

**Accounts.** `mint-worker plugins login ID` hands over to the plugin's own sign-in; `logout` and
`status` do too. The sign-in stays in the data folder of this computer. A plugin with an account
only helps the server after `mint-worker plugins allow ID`. `forbid ID` ends that for any plugin.
The server hears of allowed plugins only.

**Limits.** `mint-worker limits --data 5GB --speed 2MB --hours 22:00-07:00` sets how much a day,
how much a second and at what time of day; `off` takes one away. Outside of them the server
is told when it can ask again. Changes count at once, without a restart. A plugin that downloads
fetches at full speed; the speed limit then slows only what is sent to the server.

## Commands

`mint-worker [run]`, `join <code>`, `status` (or `--dry-run`), `install-service`,
`uninstall-service`, `update`, and `plugins`, `source`, `limits` as above. Also
`--server/--token`, `MINT_URL`/`MINT_WORKER_TOKEN`, `MINT_INVITE`, and
`MINT_CONFIG_DIR`/`MINT_DATA_DIR`.

## How it talks to the server

Everything goes through `/api/agent/v1`, and always from here to there. The heartbeat names the
plugins that may help, their versions and whether they work now. With a server of protocol 3 the
worker waits on `/wait` for questions ("who has this?") and sends what its plugins say to
`/answers`: what they have and how good it is, that they don't have it, or when to ask again. The
server then gives the song to one worker, as a `fetch` job. Questions never say who wants a song.

An older server (protocol 2) asks nothing. It hands out downloads only, for which the worker
needs a plugin that does `download`.

## Notes

- Two songs at a time, and one analysis beside them. Downloads from a `download` plugin are at
  least 15 s apart.
- Analysis is Linux-only (the decoder relies on Linux procfs) and needs ffmpeg and
  ffprobe with the `fd` protocol: system ones on `PATH`, or a static build
  downloaded automatically. Elsewhere the worker reports analysis as off.
- The worker only writes inside its config and data folders.

## Build

```sh
cargo build --release --locked            # analysis on Linux by default
cargo build --release --no-default-features   # without the analysis engine
cargo test
```
`tests/volunteer.rs` runs the program against a pretended server, with plugins made from
`examples/tiny-plugin.rs`. Sources and packages are read by `services/source-rs`, which the
launcher uses too.

Releases are made by hand: build the worker and attach it to the GitHub release as
`mint-worker-<target>`, such as `mint-worker-linux-x86_64`. `.github/workflows/worker-release.yml`
can build it for every system from an existing version tag, but it and CI are disabled on
GitHub to save minutes (`gh workflow enable worker-release.yml`).
