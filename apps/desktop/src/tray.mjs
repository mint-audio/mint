// The icon beside the clock, and the three buttons under the taskbar's picture of the window. The media keys and
// Windows' own player come from the page (`navigator.mediaSession`).
import { Menu, nativeImage, Tray } from "electron";
import { join } from "node:path";

export function createTray({ assets, press, show, quit }) {
  const picture = name => nativeImage.createFromPath(join(assets, `${name}.png`));
  const icons = Object.fromEntries(["previous", "play", "pause", "next"].map(name => [name, picture(name)]));
  const tray = new Tray(nativeImage.createFromPath(join(assets, process.platform === "win32" ? "icon.ico" : "tray.png")));
  let shown = "";
  tray.on("click", show);
  function menu(now) {
    const title = now?.title ? `${now.title}${now.artist ? ` · ${now.artist}` : ""}` : "Nothing playing";
    tray.setToolTip(now?.title ? title.slice(0, 120) : "Mint");
    tray.setContextMenu(Menu.buildFromTemplate([
      { label: title.slice(0, 60).replaceAll("&", "&&"), enabled: false }, { type: "separator" },
      { label: now?.playing ? "Pause" : "Play", enabled: !!now, click: () => press("toggle") },
      { label: "Next", enabled: !!now, click: () => press("next") }, { label: "Previous", enabled: !!now, click: () => press("previous") },
      { type: "separator" }, { label: "Open Mint", click: show }, { label: "Quit", click: quit },
    ]));
  }
  menu(null);
  return {
    player(window, now) {
      const key = JSON.stringify([now?.title, now?.artist, now?.playing]);
      if (key === shown) return;
      shown = key;
      menu(now);
      window?.setTitle(now?.title && now.playing ? `${now.title} · ${now.artist || "Mint"}` : "Mint");
      const button = (name, tooltip, command) => ({ icon: icons[name], tooltip, click: () => press(command), flags: now ? [] : ["disabled"] });
      window?.setThumbarButtons([button("previous", "Previous", "previous"), now?.playing ? button("pause", "Pause", "toggle") : button("play", "Play", "toggle"), button("next", "Next", "next")]);
    },
  };
}
