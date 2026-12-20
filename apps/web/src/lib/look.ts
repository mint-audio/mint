import { useSyncExternalStore } from "react";
import { readLook, usualLook, type Look } from "@mint/client/look";

const KEY = "mint:look";
const listeners = new Set<() => void>();
let look = load();
paint();

function load(): Look {
  try { return readLook(JSON.parse(globalThis.localStorage?.getItem(KEY) ?? "null")); } catch { return usualLook; }
}

/** Names what is turned off on the page itself, so globals.css can follow without any script. */
function paint() {
  if (typeof document === "undefined") return;
  document.documentElement.dataset.without = (["movingBackground", "colorfulBackground", "coverShrinks"] as const).filter((key) => !look[key]).join(" ");
}

export function changeLook(next: Partial<Look>) {
  look = { ...look, ...next };
  paint();
  try { localStorage.setItem(KEY, JSON.stringify(look)); } catch { /* the choice just won't persist */ }
  listeners.forEach((listener) => listener());
}

const subscribe = (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; };
/** What this browser's owner chose under Settings → Look. */
export const useLook = () => useSyncExternalStore(subscribe, () => look, () => look);
