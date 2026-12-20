# When something goes wrong

Start here. These three find most problems:

```sh
~/mint-server/bin/mint doctor        # is something missing or too old?
~/mint-server/bin/mint status        # does every service run?
~/mint-server/bin/mint logs mintd    # what does the server say?
```

**Admin portal → Health** shows the same in the browser, with what to do.

## Installing and updating

| What you see | What to do |
| --- | --- |
| `Mint's launcher runs on Linux only` | Use Linux or WSL 2. On a Mac, use a virtual machine with Linux |
| `launcher build failed` or a failed update | Read the end of `~/mint-server/logs/build.log` or `launcher-build.log`. Often the disk is full, or the memory: with 4 GB, add swap space |
| `is private or doesn't exist` | The address under `repo` in `config/mint.toml` is wrong, or names a private copy. Mint's own is `mint-audio/mint` |
| `could not reach …` | Look at your connection, then at [GitHub's status](https://www.githubstatus.com) |
| A port is taken | Choose another: `mint config set server.port 8090`, then `mint restart` |
| The new version doesn't work | `mint update --rollback` goes back, with the data from before |

## Opening Mint

| What you see | What to do |
| --- | --- |
| The page doesn't open from another computer | Use the server's address, not `localhost`, and allow the port in its firewall. WSL 2 has a network of its own: turn on [mirrored networking](https://learn.microsoft.com/windows/wsl/networking#mirrored-mode-networking) |
| Signing in fails with the right password | Open exactly the address that `mint status` shows, with the same `http` or `https` and port |
| Forgot the password | An administrator resets it under **Members**. If no administrator can get in, run `mint reset-password` |
| The phone app can't connect | Type the whole address with `https://`. Away from home it has to be one that works from everywhere |
| Changes don't show right away | Something between you and Mint doesn't pass on WebSockets. Allow them for `/ws` |

## Music

| What you see | What to do |
| --- | --- |
| The library is empty | Check the folder with `mint config show`, and that your user may read it. Big libraries take a while |
| Songs are gray | No plugin has the song. **Admin portal → Plugins → Sources** shows how often each one worked |
| A plugin doesn't answer | `mint plugins` shows its state and `mint logs NAME` why. `mint restart NAME` often helps |
| It stops with the screen off | Allow Mint to run in the background in Android's battery settings |
| Songs take long to start | On **Sources**, choose **Balanced** or **Fastest** |

## Still stuck?

[Getting help](../SUPPORT.md) says where to ask and what to send along.
