import { queuePageSchema, type QueuePage } from "@mint/client/playback";
import { getShuffleMode } from "./shuffle-mode";
export { queueContextSchema, queuePageSchema, queueOpenSchema, queueEditSchema } from "@mint/client/playback";
export type { QueueContext, QueuePage, QueueEdit } from "@mint/client/playback";
/** Adds the listener's shuffle preference to requests that shuffle (opening a shuffled queue or turning shuffle on). */
function withShuffleMode(value: unknown): unknown {
  if (!value || typeof value !== "object") return value;
  const body = value as { shuffle?: unknown; shuffleMode?: string; edit?: { action?: string; enabled?: boolean; mode?: string } };
  if (body.shuffle === true) return { ...body, shuffleMode: body.shuffleMode ?? getShuffleMode() };
  if (body.edit?.action === "shuffle" && body.edit.enabled) return { ...body, edit: { ...body.edit, mode: body.edit.mode ?? getShuffleMode() } };
  return value;
}

export async function fetchQueue(path: string, rawValue: unknown, signal: AbortSignal, fetcher: typeof fetch = fetch): Promise<QueuePage> {
  const value = withShuffleMode(rawValue);
  const response = await fetcher(`/api/player/queue${path}`, {
    method: value === undefined ? "GET" : "POST", cache: "no-store", credentials: "same-origin", signal,
    ...(value === undefined ? {} : { headers: { "content-type": "application/json" }, body: JSON.stringify(value) }),
  });
  const result = await response.json().catch(() => ({}));
  if (!response.ok) throw new Error(result.error ?? "The listening queue could not load.");
  return queuePageSchema.parse(result);
}
