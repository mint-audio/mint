import type { TrackView } from "@mint/core/events";
import type { SmartRules } from "@mint/core/music";
import type { CollectionDetail as CollectionContract } from "@mint/client";

import { forgetRecent, recall, rememberLater } from "./recent";

export type { CollectionList } from "@mint/client";
export type CollectionDetail = Omit<CollectionContract, "entries" | "rules"> & {
  rules: SmartRules | null;
  entries: (Omit<CollectionContract["entries"][number], "track"> & { track: TrackView })[];
};
/** Reads under way, which several parts of a page share. What was asked before a change doesn't answer for after it. */
const reads = new Map<string, Promise<unknown>>();
if (typeof window !== "undefined") {
  window.addEventListener("mint:authenticated", () => reads.clear());
  window.addEventListener("mint:music-changed", (event) => { reads.clear(); forgetRecent(event instanceof CustomEvent ? String(event.detail ?? "") : ""); });
}

export function musicRequest<T>(path: string, method = "GET", data?: unknown): Promise<T> {
  if (method !== "GET") { reads.clear(); forgetRecent(path); return send<T>(path, method, data); }
  const running = reads.get(path) as Promise<T> | undefined;
  if (running) return running;
  const remember = rememberLater();
  const read = send<T>(path, method).then((result) => { remember(path, result); return result; })
    .finally(() => { if (reads.get(path) === read) reads.delete(path); });
  reads.set(path, read);
  return read;
}
/** What `musicRequest` last answered, to show while it is asked again. */
export const lastMusic = <T>(path: string) => recall<T>(path);

async function send<T>(path: string, method: string, data?: unknown): Promise<T> {
  const response = await fetch(`/api/music/${path}`, { method, credentials: "same-origin", cache: "no-store",
    redirect: "error", headers: data === undefined ? undefined : { "content-type": "application/json" }, body: data === undefined ? undefined : JSON.stringify(data) });
  if (response.status === 401 && typeof window !== "undefined") window.dispatchEvent(new Event("mint:session-expired"));
  const result = await response.json().catch(() => null);
  if (!response.ok) throw new Error(typeof result?.error === "string" ? result.error : "Your music could not load. Try again.");
  if (!result || typeof result !== "object") throw new Error("Your music returned an invalid response.");
  if (method !== "GET" && typeof window !== "undefined") window.dispatchEvent(new CustomEvent("mint:music-changed", { detail: path }));
  return result as T;
}

/** A like changes no playlist, but a smart one may choose its songs by likes. */
export const onlyLike = (event: Event) => event instanceof CustomEvent && String(event.detail).startsWith("likes/");
