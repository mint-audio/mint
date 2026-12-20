# Mint for Windows

The listener from [`apps/mobile`](../mobile/README.md) in a window of its own. Its screens are the same React Native components, built for the web; where there is room they use the wide layout (`apps/mobile/src/navigation/Wide.tsx`): a sidebar, a panel for the player, lyrics and queue, and the player across the bottom. Change screens there, not here.

This folder is the program around them:

| File | What it does |
| --- | --- |
| `src/main.mjs` | Window, single instance, `mint://` links, the small always-on-top window |
| `src/preload.cjs` | Everything the page may ask for (`window.mintDesktop`; typed in `apps/mobile/src/desktop/bridge.ts`) |
| `src/page.mjs` | Serves the page and kept files under `mint-app://app/` |
| `src/files.mjs`, `records.mjs`, `settings.mjs` | Downloads, what the app remembers, and this computer's settings. The sign-in is encrypted by Windows |
| `src/requests.mjs` | Makes requests look like the phone app's, and signs in songs and pictures |
| `src/tray.mjs`, `discord.mjs`, `updates.mjs` | The icon beside the clock and the taskbar's buttons, Discord, updates |

## Build

`./build.sh` makes the installer on Linux or WSL; Wine isn't needed. `--out DIR` puts it in another folder. The server builds and offers the app itself: see [self-hosting](../../docs/self-hosting.md#phone-and-windows-apps). To try changes without installing, use `./build.sh --page` and then `npm start`.

Updates are signed with `~/.config/mint/desktop-update.key`, made by the first build. Installed apps only accept updates signed with that key, so keep it and don't share it. The installer itself has no certificate that Windows knows; buying one removes the question Windows asks on the first run.

For a trial that leaves a real Mint on the same computer alone, set `MINT_DESKTOP_DATA` to an empty folder. `--hidden` starts beside the clock.
