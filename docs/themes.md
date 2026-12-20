# Themes

A theme changes more than colors: it can move the places and the player, rename them, redraw covers and bring its own art. Everyone picks one for each device under **Settings → Look**; an admin picks the one this Mint opens with.

## What comes with Mint

| Theme | What it is |
| --- | --- |
| Mint | Colors from your music |
| Blocks | A hotbar, inventory slots and a morning outside |
| Desktop 95 | Windows, a taskbar and a CD player |
| Terminal | Only text, on an old screen |
| Pocket | A handheld with a four-color screen |
| Hi-Fi | Walnut, cream and a turning record |
| Arcade | Neon, a sun and a road |
| The Press | A front page |

They work in the browser and in the phone app. On a phone the places and the player stay at the bottom, drawn the theme's way.

## Real game textures for Blocks

Mint's own Blocks art is drawn for Mint. If Minecraft is installed on the computer that runs Mint, Blocks can wear the real thing:

```sh
mint config set features.game_textures auto
mint restart
```

`auto` looks in `~/.minecraft`, in the macOS folder and, under WSL, in each Windows user's `AppData\Roaming\.minecraft`. You can give the folder's full path instead. An empty value turns it off and deletes the copy.

Each time Mint starts, the launcher gathers about 25 pictures from that copy into `data/looks/game.zip`, when the game is newer than the last one. Only people signed in to this Mint can load them. The pictures belong to the game's makers: they are not in this repository, in releases or in the phone app, so keep them out of commits. In a browser, a member can also pick a resource pack of their own; it stays in that browser.

## Making one

**Make your own** shows every option beside a live preview. **Ask an AI** copies a question for any assistant; paste its answer back. Extra CSS works only in your own browser and is left out when a theme is shared.

## For developers

- The format is `themeSchema` in `packages/client/src/theme.ts`. Unknown or invalid values fall back, so older apps can read newer themes.
- `layout` says where things are, `look` picks the art, `words` renames places.
- Browser: `apps/web/src/browser/looks.css` and `look-parts.tsx`. Phone: `apps/mobile/src/ui/looks.tsx`.
- Mint's pixel art is made by `apps/web/scripts/draw-looks.py`; pixel icons are in `packages/client/src/pixels.ts`.
- Browsers redraw covers themselves. Phones ask the server: `/api/image` and `/api/artwork/{id}` take `look=pixel`, or `look=dither` / `look=tone` with `inks=` four colors, dark to light, joined by `-`.
