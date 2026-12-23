# Self-host Mint

Mint runs a Rust application and media service behind Caddy, with PostgreSQL and Redis on private connections. The same origin serves the browser, `/api/`, and `/ws`. Node.js 22+ is required for the browser build, not for serving it.

## Install with the Mint launcher

New here? The [install guide](install.md) goes from nothing to the first song. In short: on Linux (including WSL 2), run `run-local.sh`. It creates `~/mint-server`, then builds and runs the services and the browser app. Open the exact URL it prints; browser requests are checked against the configured origin. The first admin password is kept in `~/mint-server/config/admin-password`.

```sh
~/mint-server/bin/mint status
~/mint-server/bin/mint logs mintd
~/mint-server/bin/mint config caddyfile
~/mint-server/bin/mint update --check
```

With `mint service install`, each log stays around 20 MB with one older copy beside it (`logs/*.log.1`). Without the service, long logs are only moved aside when Mint starts.

The launcher uses `config/mint.toml` for settings and `config/mint.env` for secrets and service overrides. LAN HTTP is suitable for a trusted local network. For Internet access, use a domain with Caddy HTTPS or a configured Cloudflare Tunnel. Do not expose service ports directly.

### Database and storage

Start with **empty application and catalog databases**. Mint refuses legacy schemas rather than updating them in place. Keep existing databases, secrets, and configs backed up; use a separate Mint home with new database storage. Your existing music folder can be mounted read-only and re-indexed. Do not delete the old databases to upgrade.

Keep PostgreSQL, Redis, media RPC, provider credentials, and admin bootstrap files private. Back up the database and its encryption key together; the launcher [does this every night](#backups).

### Updates

An admin can open **Health** in the browser and choose **Update tonight** when a new version is ready. Mint then installs it in the quiet hour (`updates.quiet_hour`, 4:00 by default). This needs `mint service install`.

To leave it all to the server, choose `apply` for **Auto update** in the launcher's Settings, or run `mint config set updates.auto_update apply`. Mint then installs every update by itself in the quiet hour. If the new version doesn't run well, Mint goes back to the one before by itself and doesn't try that one again. `notify` (the default) only says that there is an update, and `off` doesn't look.

`mint update` builds a release before switching over and takes database backups for rollback. `mint update --rollback` goes back one release, with the data from before the update: it says how old that copy is, asks, and saves today's data first. If the older release doesn't run, everything is put back. Running it again returns to the newer release and its data. The fresh-schema boundary still requires a separate install. The launcher in `bin/mint` is updated with the release. If it ever falls behind, it updates itself the next time you run it; it never goes back to an older one, not even after a rollback.

## Music and plugins

[Plugins](plugins.md) bring music from elsewhere. A new Mint installs one, **Free music**, with songs under open licenses; `mint plugins remove free-music` takes it away for good, and `mint start --no-plugin` begins without it. More can be added by their web address in the admin portal, or installed as programs from [sources](plugins.md#sources), with `mint source add` or under **Plugins** in the launcher. Programs run with the rights of Mint, so only add sources you trust. Requests and imports of songs that aren't in the library need a plugin that finds them; without any plugin, Mint plays the music you have.

Some plugins can use an account of yours: `mint plugins login ID`, or the Accounts tab in the launcher. The plugin's own page says what it is for.

The launcher runs the Rust metadata catalog with Mint. Catalog and plugin outages can affect discovery or imports without preventing playback of available local files. See [catalog operations](../services/catalog-rs/README.md) and [music imports](imports.md).

### Where songs come from

When more than one source has a song, Mint asks them, compares what they offer and takes one. Sources are your plugins, and the plugins of volunteers. All settings are in **Admin portal → Plugins → Sources**:

| How Mint chooses | |
| --- | --- |
| Balanced (default) | Good quality that also starts quickly. A better copy may follow later. |
| Best quality | Lossless where a source has it. Songs may take longer to start. |
| Fastest | Whatever plays first |
| In order | The first source in your order that has the song |

- **Members may choose for themselves** gives everybody the same choice in their own settings, under **Where songs come from**. There is only one copy of a song on the server. If it is already good enough for somebody's choice, they hear that one.
- **Look around for at most** is how long a song waits for the answers. A source that is slower isn't waited for.
- **Highest quality to keep** protects your disk, whatever members choose: compressed songs take 4 to 10 MB, CD quality about 25 MB, studio quality 80 MB and more.
- **Order** decides between equally good sources. A switch beside each turns it off without removing the plugin.

**Versions** on the same page shows what each plugin's files have proven to be, and how many songs it would improve. **Use for all** puts those songs in line, the worst first, and replaces their files one at a time; **Stop** ends it. It waits while members wait for downloads, skips a song for as long as it is playing somewhere, and waits while the music drive is full. A file that turns out no better than the old one is thrown away. While a plugin doesn't answer, its run rests and goes on later. Songs that are in line for one plugin stay there when you use a second one; its turn comes after that. Songs keep their likes, playlists and history, and the server's own music is never replaced.

**When a plugin with better copies is added**, Mint can ask you with a notice on the Health page (default), use them by itself, or do nothing. Only **Use them by itself** replaces songs that nobody picked, and it can take a lot of storage, as lossless files are often several times as big; Mint shows how much before you switch it on. The notice goes when it isn't true any more, such as after the plugin was removed. Members pick a copy of one song or album under **Versions** in its ⋯ menu, for up to 300 songs a day, and only one at least as good as what plays. Administrators may pick any copy, also a smaller one, and Mint doesn't replace that by itself.

The same page shows how often each source worked, how quickly it answered and how good its songs were. **Compare sources** tries a few songs everywhere; it loads only the beginning of each and keeps nothing. A song's details say under **Why this one?** where it came from and who else had it.

### Volunteers

Friends can help with their computers. A volunteer runs a small program, `mint-worker`, on Linux, Windows or macOS: make an invite under **Admin portal → More → Workers**. It can analyze songs (on Linux), and fetch them with plugins the volunteer installed:

```sh
mint-worker plugins add https://plugins.example.org/    # shows the source and its key, and asks
mint-worker plugins install demo
mint-worker plugins                                     # what is installed
mint-worker plugins login demo                          # sign in, if the plugin has an account
mint-worker plugins allow demo                          # only then may the account help this server
```

- **The volunteer decides.** A server can suggest plugins, but never installs one or signs in anywhere. The sign-in stays on the volunteer's computer.
- **An account helps only after `allow`**, because everybody on your Mint can then play what it finds. `mint-worker plugins forbid demo` ends that.
- **Limits** for the data per day, the speed and the hours: `mint-worker limits --data 5GB --speed 2MB --hours 22:00-07:00`.
- Volunteers learn which songs are looked for, but not who wants them.

Volunteers' plugins are in **Sources** like yours, with their own numbers. [The program's own notes](../services/worker-rs/README.md) have the rest.

## Features to turn on

Music videos are off by default because each one takes roughly 50 to 100 MB. To let listeners switch a song to its official video, turn on **Music videos** in the launcher's Settings, or set `music_videos = true` under `[features]`, then run `mint restart`. A video is downloaded the first time someone switches to it and removed after 60 days without a viewer. Turning the setting off deletes the saved videos at the next restart. Songs always play the album audio either way.

**Singing along** comes with the plugin **Karaoke**, which turns the singer down while the lyrics show. A server that used Sing before it was a plugin gets it with the update, with its model and everything it had made. On another server, add Mint's own plugins to your sources and install it as in [Plugins](plugins.md#sources). Then open **Admin portal → Plugins → Karaoke → Settings**:

| Choice | What it does | Needs |
| --- | --- | --- |
| Basic (default) | Each player lowers whatever is in the middle of the song. Some voice stays, and some music goes with it. | Nothing |
| Demucs | The server splits the song into the singer and the music, on the processor. | 180 MB on disk and about 7 GB of free memory while it works |
| RoFormer | The same with a better model, on the graphics card. | An NVIDIA card with 6 GB of memory and driver 580 or newer, x86-64, 1.9 GB to download and 2.7 GB on disk |

After choosing Demucs or RoFormer, press **Download** there. Mint checks every file, and the plugin tries the model on your computer. No restart is needed. **Karaoke on this server** in the admin portal says whether it works, how long a song takes and how many copies there are. A song is split the first time someone sings along, which takes about 20 seconds on a fast graphics card and one to two minutes on a processor; until then it plays the Basic way. Copies (about 8 MB each, at most 10 GB) are not backed up. Choosing another way removes the files of the old one when Mint starts again. Safari and iPhones always use Basic.

**Mix** is a plugin as well, and needs Karaoke with Demucs or RoFormer; the launcher offers Karaoke when you install Mix. A server where somebody had a mix before it was a plugin gets both with the update, with every mix. Mix makes a DJ mix of a playlist, an album or the liked songs: Karaoke takes every song apart into the singer, the music, the bass and the drums, and Mix puts them together on one beat. Taking a song apart takes about 45 seconds on a fast graphics card and a few minutes on a processor, and happens once per song. With an NVIDIA card that has nothing else to do, Mix prepares the 600 most liked and played songs ahead of time. Karaoke keeps the parts (about 16 MB a song, at most 20 GB), and Mix keeps finished mixes in `cache/plugins/mix` (at most 10 GB); neither is backed up, because they can be made again. The phone app opens the same mixes in a page of its own.

**The DJ** is a plugin too: somebody who plays sets by a listener's taste, says a word before each of them and takes wishes. Every server that had Mint before gets it with the update, with its personas, keys and settings. On a new one, install **DJ** from Mint's own plugins. It speaks with each device's own voice, and in browsers with a better one that is downloaded once (about 90 MB). Under **Admin portal → DJ** you can make personas, connect [Fish Audio](https://fish.audio) for voices on every device and a language model that writes what they say, and choose how much new music it brings.

An assistant that members can ask for anything is off until you connect an AI service: run `mint assistant login`, or press `a` under **Accounts** in the launcher. [The assistant](assistant.md) explains what is sent where.

**Selling memberships** is off by default. If you own or license everything in your library, Mint can charge for accounts through Stripe: see [Selling memberships](billing.md).

**One sign-in for several apps** is there if you run Stem, a server that speaks OpenID Connect: see [Sign in with Stem](stem.md). Mint's own accounts and passwords stay.

Lyrics can be translated if you run a [LibreTranslate](https://github.com/LibreTranslate/LibreTranslate) server; no account is needed. Put its address in **Lyrics translation** in the launcher's Settings, or set `translate_url = "http://127.0.0.1:5000"` under `[features]`, then run `mint restart`. Only the words of the lyrics are sent to it. Without an address the Translate button does not appear. Reading Korean, Cyrillic and Greek lyrics in Latin letters works without it.

Listeners can also play the library in apps that speak the Subsonic API, such as Symfonium or Feishin. This is off by default: turn on **Other music apps** in the launcher's Settings, or set `other_apps = true` under `[features]`, then run `mint restart`. Each listener then finds **Connect an app** under Settings → Devices, which makes a separate password for that app; their Mint password never works there. These apps can browse, play, like songs, edit playlists and add to the listening history. They don't have Jams, Blends, stations or the DJ, and Mint has no genres or track numbers to give them. Use HTTPS, because such apps send their sign-in with every request.

## Phone and Windows apps

Mint can make its Android and Windows apps itself and offer them to everybody who uses your server. Both are off until you switch them on, here or in the launcher's Settings:

```sh
~/mint-server/bin/mint config set updates.android_app true
~/mint-server/bin/mint config set updates.windows_app true
~/mint-server/bin/mint apps          # what is offered, and whether a new one is being built
~/mint-server/bin/mint apps build    # build now; add android or windows for only one
```

With `mint service install`, the server then builds the app from the version it runs: once after switching it on, and after each update that changed the app. This takes 10 to 20 minutes in the background while Mint keeps working. Mint offers what it built without trying it, so test changes before you push them.

| App | Needs on the server |
| --- | --- |
| Android | About 12 GB of disk, 8 GB of memory, and the Android tools, which `mint doctor --install` downloads |
| Windows | About 3 GB of disk. It is built on Linux too |

If an app can't be built, people keep the one they have, and `mint apps` and the **Health** page say what went wrong. Going back to an older Mint doesn't take the app back; phones keep the newer one.

The browser shows **Get the Android app** under **Settings → Devices**, with a code to scan, and phones with an older build show **Update Mint** on Home and in Settings. The file can be downloaded without signing in; it holds no accounts or keys. An app installed before updates were offered needs the new build installed by hand once.

**Get the Windows app** is in the same place, and installed ones update themselves from your server. The installer has no certificate from Microsoft's list, so Windows asks once whether to run it. To let members show what they play on Discord, make an application at [discord.com/developers/applications](https://discord.com/developers/applications) and put its Application ID in **Discord application** in the launcher (`server.discord_app`); each member then switches it on under **Settings → This computer**. See [the app's own notes](../apps/desktop/README.md).

Phones only accept an update signed with the same key as the app they have, and so does the Windows app. The keys are in `~/.config/mint` on the server, made by the first build, and are not in Mint's backups. Keep a copy somewhere private: without the Android key everybody has to remove the app, and their downloads, to install a new one. If you built the apps on another computer before, copy that folder to the server before switching this on.

## Backups

With the launcher installed as a service (`mint service install`), Mint saves accounts, playlists, history, settings and keys every night in the quiet hour, to `data/nightly` in the Mint home, and keeps the newest seven. `mint status` and the **Health** page say when the last one was made.

```sh
~/mint-server/bin/mint backup                                          # make one now
~/mint-server/bin/mint restore                                         # choose one and put it back
~/mint-server/bin/mint config set backups.copy_to /mnt/drive/mint      # also copy to another drive
```

Without a second folder, a dead disk takes the backups with it, and downloaded songs are not backed up. `backups.copy_to` gets every nightly backup and the downloaded music; your own music library and saved videos are not included. Make the folder on the drive yourself: Mint never creates it, so an unplugged drive shows up as a problem instead of filling the system disk. Backups hold keys and the admin password in plain form, so treat that drive like a password.

`mint restore` first saves today's data, loads the backup beside it and only then switches over. If Mint doesn't run afterwards, everything is put back. Downloaded songs missing from the server are copied back from the second folder. Settings (`mint.toml`) stay as they are unless you say yes when asked, or add `--settings`.

For [plugins on the server](plugins.md#sources), backups hold the addresses of the sources, which can contain passwords, what was installed and the sign-ins of plugins, but not the programs. If a program is missing after a restore, Mint names the plugin and offers to install it again; with `--yes` it prints the commands instead.

The data of [plugins that are a feature](plugins.md#plugins-that-are-a-feature) is in backups too, up to 1 GB for each. `mint status` and `mint backup` name one whose data was left out.

## Move to a new computer

1. On the old computer, with a drive connected and an empty folder on it, save everything and stop Mint. If it runs as a service, remove that first with `mint service uninstall`, so it doesn't start again.

   ```sh
   ~/mint-server/bin/mint config set backups.copy_to /mnt/drive/mint
   ~/mint-server/bin/mint stop
   ~/mint-server/bin/mint backup
   ```

2. Copy what the backup leaves out, if you have it: your own music folder (put it in the same place), the phone and Windows apps in `data/app`, and the keys that sign them, in `~/.config/mint`. The key of [your own plugin source](writing-plugins.md#making-a-source) is there too, if you make plugins. Put the keys back before step 4, so the new computer doesn't make its own.
3. On the new computer, [install Mint](#install-with-the-mint-launcher) and let it start once.
4. Run `~/mint-server/bin/mint restore /mnt/drive/mint --settings`. Accounts, playlists, history, downloaded songs, settings and keys come back; ports and tool locations stay the new computer's. It says so if your own music folder isn't there. Say yes when it offers to install your plugins again. If one came from a folder on the old computer, copy that folder to the same place first. Sign-ins of plugins come back too; `mint plugins status` shows any that have expired since. If Mint was connected with [Stem](stem.md), run `mint stem connect` again: its secret isn't in backups.
5. Open the address it prints and sign in as before. If the address changed, everybody signs in there again. Then run `mint service install`.

Keep the old computer's Mint folder until you have checked the new one, but don't run both: what people do on one never reaches the other.

## Troubleshooting

More in [When something goes wrong](troubleshooting.md).

- **Cannot sign in:** open the configured origin, including its scheme and port. Check Caddy and `mintd` logs locally without sharing session tokens.
- **Let a friend in:** an admin opens **Members** in the browser and chooses **Invite someone** for a link and QR code that work once, for 7 days. The friend picks a name and password and is signed in without waiting for approval. In the phone app, they can paste the link as the server. Make invites at the address friends use, not `localhost`.
- **Someone asked to join:** admins see a message and a badge while Mint is open in a browser, or a system alert for a background tab after choosing **Alert me about requests** in **Members**. The phone app only says to open a browser. The person waiting can leave their page open; it signs in by itself once approved. Turned someone down by mistake? Find them under **Declined** in **Members**.
- **Forgot a password:** an admin can open **Members** in the browser and choose **Reset password**, which shows a temporary password once. If no admin can sign in, run `mint reset-password` on the server; add an email for an account other than the configured admin. Both sign that person out everywhere. `config/admin-password` only holds the first password and is not updated.
- **Library is empty:** verify that the media service can read the original folder, then check indexing progress.
- **Uploads for missed songs unavailable:** it needs a reachable HTTPS origin and compatible FFmpeg and ffprobe. `mint doctor` checks the local tools.

## Speed and server size

Measured in December 2026 on a home PC (Intel i7-12700K, WSL 2) with 14,000 songs. The load came from the same PC, so your connection isn't part of it.

| What | Measured |
| --- | --- |
| Opening a page in the browser, through Cloudflare | Home 0.6 s, other pages 0.2–0.6 s until the largest part is drawn |
| First visit | 500 KB of compressed JavaScript; the admin portal is loaded only for administrators |
| Page loads at once | 173 a second on 9 cores, with 95% of the requests answered within 11 ms; at most about 230 a second |
| Sending songs | 489 whole songs a second (11 Gbit/s) on 7 cores |
| A quiet server | about 340 MB of memory besides PostgreSQL's 256 MB cache |
| A song | 3.5 MB on disk as downloaded (about 130 kbit/s), plus about 23 KB in the database |

Playing a song only copies a file, so listeners cost upload speed and hardly any processor time. Opening pages is what works the database, and that grows with the library.

## How big a server

These are estimates from the numbers above, not tests with real people. They assume that one member in ten listens at the busiest moment, that a rented core does a third of the work of a core here, and a library of up to about 20,000 songs.

| Members | Listening at once | Processor | Memory | Upload |
| --- | --- | --- | --- | --- |
| up to 25 | 3 | 2 cores | 4 GB | 5 Mbit/s |
| 100 | 10 | 2 cores | 4 GB | 10 Mbit/s |
| 500 | 50 | 4 cores | 8 GB | 25 Mbit/s |
| 1,000 | 100 | 4–8 cores | 16 GB | 50 Mbit/s |
| 5,000 | 500 | 8–16 cores | 32 GB | 250 Mbit/s |

- **Disk:** 20 GB for Mint, its tools and builds, plus 3.5 GB for every 1,000 downloaded songs. Your own FLAC files are often ten times as big. Caches for Karaoke and Mix can take up to 40 GB more.
- **Traffic:** about 60 MB for an hour of listening. A thousand members who listen an hour a day use about 1.8 TB a month.
- **Updates** are compiled on the server. With 4 GB of memory, add swap space or expect that to be slow.
- **[Karaoke and Mix](#features-to-turn-on)** need about 7 GB of free memory, or an NVIDIA card with 6 GB, and take one song at a time. Leave them off on a small server.
- **More than that** hasn't been tried. Mint runs on one computer, so the next step is a faster one, not a second one.
- **Price:** in 2026 rented servers of 2 to 16 shared cores were [reported](https://stackfreeks.com/blog/hetzner-review-2026/) at about €5 to €30 a month at a low-cost European host, and several times that with cores of your own. Prices rose twice that year, so look them up. A spare PC at home works as well if its upload is fast enough.
