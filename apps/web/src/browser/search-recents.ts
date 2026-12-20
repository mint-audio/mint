import { useSyncExternalStore } from "react";
import { recentPicks, withoutPick, withPick, type RecentPick } from "@mint/client/search";

const KEY = "mint:recent-picks";
const EVENT = "mint:recent-picks";
const empty: RecentPick[] = [];
let raw: string | null = null;
let value: RecentPick[] = empty;

export function readPicks(): RecentPick[] {
  if (typeof window === "undefined") return empty;
  try {
    const stored = localStorage.getItem(KEY);
    if (stored === raw) return value;
    raw = stored;
    value = recentPicks(JSON.parse(stored ?? "[]"));
  } catch {
    raw = null;
    value = empty;
  }
  return value;
}

function write(next: RecentPick[]) {
  try { localStorage.setItem(KEY, JSON.stringify(next)); } catch { /* storage may be full or blocked */ }
  window.dispatchEvent(new Event(EVENT));
}

export function addPick(pick: RecentPick) {
  write(withPick(readPicks(), pick));
}

export function removePick(pick: Pick<RecentPick, "id" | "kind">) {
  write(withoutPick(readPicks(), pick));
}

export function clearPicks() {
  write([]);
}

function subscribe(listener: () => void) {
  window.addEventListener("storage", listener);
  window.addEventListener(EVENT, listener);
  return () => {
    window.removeEventListener("storage", listener);
    window.removeEventListener(EVENT, listener);
  };
}

export function useRecentPicks() {
  return useSyncExternalStore(subscribe, readPicks, () => empty);
}
