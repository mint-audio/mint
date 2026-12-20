/** Every key Mint listens to, as Settings lists them. */
export const shortcuts: readonly { action: string; keys: readonly string[]; alternate?: readonly string[] }[] = [
  { action: "Play or pause", keys: ["Space"] },
  { action: "Next song", keys: ["Shift", "→"] },
  { action: "Previous song", keys: ["Shift", "←"] },
  { action: "Forward or back 10 seconds", keys: ["→"], alternate: ["←"] },
  { action: "Volume up or down", keys: ["Shift", "↑"], alternate: ["Shift", "↓"] },
  { action: "Mute", keys: ["M"] },
  { action: "Shuffle", keys: ["S"] },
  { action: "Like the song", keys: ["L"] },
  { action: "Search", keys: ["/"], alternate: ["Ctrl/⌘", "K"] },
  { action: "Ask Mint, where there is an assistant", keys: ["J"] },
  { action: "Close Now Playing", keys: ["Esc"] },
  { action: "Show this list", keys: ["?"] },
];

export type PlayerKey = "toggle" | "next" | "previous" | "forward" | "back" | "louder" | "quieter" | "mute" | "shuffle" | "like";
type Keys = Pick<KeyboardEvent, "key" | "code" | "shiftKey" | "ctrlKey" | "metaKey" | "altKey">;
/** Which keys the focused control needs for itself; null when it needs all of them. */
export type KeyFocus = { space: boolean; arrows: boolean } | null;

export function playerKey(event: Keys, focus: KeyFocus): PlayerKey | null {
  if (!focus || event.ctrlKey || event.metaKey || event.altKey) return null;
  if (event.code === "Space") return focus.space ? null : "toggle";
  if (event.key.startsWith("Arrow")) {
    if (focus.arrows) return null;
    if (event.key === "ArrowRight") return event.shiftKey ? "next" : "forward";
    if (event.key === "ArrowLeft") return event.shiftKey ? "previous" : "back";
    return !event.shiftKey ? null : event.key === "ArrowUp" ? "louder" : event.key === "ArrowDown" ? "quieter" : null;
  }
  const letter = event.key.toLowerCase();
  return letter === "m" ? "mute" : letter === "s" ? "shuffle" : letter === "l" ? "like" : null;
}

/** `clicked`: the mouse put the focus there, so Space is still the player's and not the button's. */
export function keyFocus(target: EventTarget | null, clicked: boolean): KeyFocus {
  if (!(target instanceof Element)) return { space: false, arrows: false };
  if (target.closest("textarea,select,input:not([type=range]),[contenteditable=true],[role=menu],[role=listbox]")) return null;
  return {
    space: !clicked && !!target.closest("button,summary,[role=button],[role=tab],[role=slider]"),
    arrows: !!target.closest("input,[role=slider],[role=tab],[role=radio]"),
  };
}

/** An open menu or dialog keeps the keys. `music` lets the full-screen lyrics and DJ through: they are still the player. */
export function overlayOpen(music = false) {
  return !!document.querySelector(`dialog[open]${music ? ":not(.lyrics-overlay)" : ""},[role=menu],[aria-modal=true]:not(.player-sheet)${music ? ":not([data-host-screen])" : ""}`);
}
