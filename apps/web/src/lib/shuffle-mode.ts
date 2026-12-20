import type { ShuffleMode } from "@mint/client/sound";

export type { ShuffleMode };

const KEY = "mint.shuffle-mode";
const listeners = new Set<() => void>();

/** "spread" (fewer repeats) unless the listener chose plain random shuffling on this device. */
export function getShuffleMode(): ShuffleMode {
  try {
    return globalThis.localStorage?.getItem(KEY) === "random" ? "random" : "spread";
  } catch { return "spread"; }
}

export function setShuffleMode(mode: ShuffleMode) {
  try { globalThis.localStorage?.setItem(KEY, mode); } catch { /* the choice just won't persist */ }
  for (const listener of listeners) listener();
}

export function subscribeShuffleMode(listener: () => void) {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}

/** Autoplay: similar songs carry on when the queue runs out. On unless the listener turned it off on this device. */
const AUTOPLAY_KEY = "mint.autoplay";
const autoplayListeners = new Set<() => void>();

export function getAutoplay(): boolean {
  try { return globalThis.localStorage?.getItem(AUTOPLAY_KEY) !== "off"; } catch { return true; }
}

export function setAutoplay(on: boolean) {
  try { globalThis.localStorage?.setItem(AUTOPLAY_KEY, on ? "on" : "off"); } catch { /* the choice just won't persist */ }
  for (const listener of autoplayListeners) listener();
}

export function subscribeAutoplay(listener: () => void) {
  autoplayListeners.add(listener);
  return () => { autoplayListeners.delete(listener); };
}

/** Whether songs played on this device count in the listening history. */
const HISTORY_KEY = "mint.save-history";
const historyListeners = new Set<() => void>();

export function getSaveHistory(): boolean {
  try { return globalThis.localStorage?.getItem(HISTORY_KEY) !== "off"; } catch { return true; }
}

export function setSaveHistory(on: boolean) {
  try { globalThis.localStorage?.setItem(HISTORY_KEY, on ? "on" : "off"); } catch { /* the choice just won't persist */ }
  for (const listener of historyListeners) listener();
}

export function subscribeSaveHistory(listener: () => void) {
  historyListeners.add(listener);
  return () => { historyListeners.delete(listener); };
}

/** How much sound this browser asks for. A plan can allow less, and then the server sends that. */
export type Sound = "best" | "standard" | "small";
const SOUND_KEY = "mint.sound";
const soundListeners = new Set<() => void>();
export function getSound(): Sound {
  try { const sound = globalThis.localStorage?.getItem(SOUND_KEY); return sound === "standard" || sound === "small" ? sound : "best"; } catch { return "best"; }
}
export function setSound(sound: Sound) {
  try { globalThis.localStorage?.setItem(SOUND_KEY, sound); } catch { /* the choice just won't persist */ }
  for (const listener of soundListeners) listener();
}
export function subscribeSound(listener: () => void) {
  soundListeners.add(listener);
  return () => { soundListeners.delete(listener); };
}
/** The smaller copy to ask for, if any. Browsers without Opus get MP3. */
export function soundFormat(sound: Sound, opus: boolean) {
  return sound === "best" ? "" : `?format=${sound === "small" ? opus ? "opus" : "mp3-small" : opus ? "opus-standard" : "mp3"}`;
}

/** Smart shuffle: shuffling plus new songs mixed in. It only applies while shuffle itself is on. */
const SMART_KEY = "mint.smart-shuffle";
const smartListeners = new Set<() => void>();
let recommended: ReadonlySet<string> = new Set();

export function getSmartShuffle(): boolean {
  try { return globalThis.localStorage?.getItem(SMART_KEY) === "on"; } catch { return false; }
}

export function setSmartShuffle(on: boolean) {
  if (getSmartShuffle() === on) return;
  try { globalThis.localStorage?.setItem(SMART_KEY, on ? "on" : "off"); } catch { /* the choice just won't persist */ }
  for (const listener of smartListeners) listener();
}

/** Library track ids that smart shuffle added, so lists can mark them. */
export function getRecommended() { return recommended; }

export function markRecommended(trackId: string) {
  recommended = new Set(recommended).add(trackId);
  for (const listener of smartListeners) listener();
}

export function subscribeSmartShuffle(listener: () => void) {
  smartListeners.add(listener);
  return () => { smartListeners.delete(listener); };
}
