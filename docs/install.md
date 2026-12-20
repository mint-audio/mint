# Install Mint

It takes a few commands and then 10 to 30 minutes of waiting, because Mint is built on your computer.

## What you need

- **Linux**, or Windows with [WSL 2](https://learn.microsoft.com/windows/wsl/install). Ubuntu, Debian, Fedora and Arch are set up for you; on others you install the tools yourself, and Mint says which.
- **2 cores, 4 GB of memory and 20 GB of free disk**, plus room for music. [How big a server?](self-hosting.md#how-big-a-server)
- **An account that may use `sudo`**, for the tools Mint needs: PostgreSQL, Redis, FFmpeg, Caddy, Node.js and Rust.

You don't need a domain, Docker, a GitHub account or an account at any music service.

## 1. Run the installer

```sh
curl -fsSLO https://raw.githubusercontent.com/mint-audio/mint/develop/run-local.sh
bash run-local.sh
```

It shows what it wants to install and asks first. Then it asks how people will reach Mint:

- **LAN**: on your own network, such as `http://192.168.1.20:8080`. Choose this if you aren't sure; you can change it later.
- **Domain**: from everywhere, with HTTPS. The domain has to point at your computer, with ports 80 and 443 open. Can't open ports? A [Cloudflare Tunnel](self-hosting.md) works without.

Everything goes into `~/mint-server`. Nothing else on your computer is changed, apart from the tools.

## 2. Sign in

Open the address the installer shows. The email of the first account is in `~/mint-server/config/mint.toml`, its password in `~/mint-server/config/admin-password`. Change the password in Mint's settings.

## 3. Add music

**Music you have:** tell Mint where it is. It only reads the folder and never changes a file.

```sh
~/mint-server/bin/mint config set music.library_dir /path/to/your/music
~/mint-server/bin/mint restart
```

On WSL, your Windows music folder is `/mnt/c/Users/YOU/Music`. Songs show up while Mint goes through the folder.

**No music yet?** Search for something. The plugin **Free music** is there from the start, with songs under open licenses. [Plugins](plugins.md) can bring more.

## 4. Keep it running

```sh
~/mint-server/bin/mint service install
```

Now Mint starts with the computer and makes a backup every night. To let a friend in, open **Members** in the admin portal and choose **Invite someone**. For phones, see [the Android and Windows apps](self-hosting.md#phone-and-windows-apps).

## Good to know

| To | Run |
| --- | --- |
| open the control panel in the terminal | `~/mint-server/bin/mint` |
| see whether everything runs | `~/mint-server/bin/mint status` |
| find out what is missing | `~/mint-server/bin/mint doctor` |
| update | `~/mint-server/bin/mint update` |
| go back to the version before | `~/mint-server/bin/mint update --rollback` |
| save a backup now | `~/mint-server/bin/mint backup` |
| stop | `~/mint-server/bin/mint stop` |

**Remove Mint:** run `mint service uninstall` and `mint stop`, then delete `~/mint-server`. That folder also holds accounts, playlists, backups and downloaded songs, so copy what you want to keep. Your own music folder isn't in it, unless you put songs into `~/mint-server/data/music/library`.

Next: [Self-hosting](self-hosting.md) has everything else. Stuck? [When something goes wrong](troubleshooting.md).
