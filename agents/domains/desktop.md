# Windows app (`desktop`)

> The Electron program around the web build of the Expo listener: window, tray, media buttons, kept files, Discord, signed updates and the installer.

## Boundaries

- Own the Windows program, not its screens: those are in `apps/mobile`. `build.sh` only makes the installer and its `.sig`; offering it is the launcher's job (`services/mint-launcher/src/apps.rs`).

## Invariants

- The launcher runs `build.sh --out DIR` with `MINT_APP_VERSION`, `MINT_APP_BUILD` and `MINT_APP_RELEASE`. Keep the file name `mint-<version>-<build>.exe`, because the build number decides what is newer, and keep the script working by hand without these. Installed apps only accept updates signed with `~/.config/mint/desktop-update.key`.

## Entry points and gotchas

- Start at `src/main.mjs`; `apps/desktop/README.md` lists what each file does. Nothing opens the app before members get it, so test a change to this folder on Windows before you push.

<!-- agents:generated:start — do not edit below; run `npm run agents:sync` -->

## Generated map

- **Scope:** The Electron program around the web build of the Expo listener: window, tray, media buttons, kept files, Discord, signed updates and the installer.
- **Read before editing:** [apps/desktop/README.md](../../apps/desktop/README.md), [DESIGN.md](../../DESIGN.md).
- **Imports from:** none
- **Imported by:** none
- **Live detail:** `npm run agents -- map desktop` (exports, line counts, cross-domain import edges).

### Owned files (25)

- `apps/desktop/` `.gitignore`, `README.md`, `build.sh`, `package.json`
- `apps/desktop/assets/` `icon.ico`, `next.png`, `pause.png`, `play.png`, `previous.png`, `tray.png`
- `apps/desktop/scripts/` `icons.mjs`, `pack.mjs`, `sign.mjs`
- `apps/desktop/src/` `discord.mjs`, `files.mjs`, `main.mjs`, `page.mjs`, `preload.cjs`, `records.mjs`, `requests.mjs`, `settings.mjs`, `studio.cjs`, `tray.mjs`, `updates.mjs`
- `apps/desktop/tests/` `desktop.test.mjs`

### Validate

Owned tests: 1.

```bash
node --test apps/desktop/tests/desktop.test.mjs
npm --prefix apps/desktop test
```

<!-- agents:generated:end -->
