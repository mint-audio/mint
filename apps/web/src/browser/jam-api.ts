import * as z from "zod";
import { jamPreviewSchema, jamViewSchema, jamVisitSchema, type JamPreview, type JamReaction, type JamView, type JamVisit } from "./jam-state";

export class JamError extends Error {
  constructor(message: string, readonly status: number, readonly ended = false) { super(message); }
}

export type PollResult = ({ kind: "view"; view: JamView } | { kind: "unchanged"; revision: number; serverNowMs: number }) & { reacted: JamReaction[] };
export type Timed<T> = T & { sentAt: number; receivedAt: number };

const reactedSchema = z.object({ reacted: z.array(z.object({ id: z.number(), emoji: z.string(), from: z.string() })) });
const unchangedSchema = z.object({ unchanged: z.literal(true), revision: z.number(), serverNowMs: z.number() });

async function body(response: Response): Promise<unknown> {
  if (!response.headers.get("content-type")?.toLowerCase().includes("application/json")) return null;
  return response.json().catch(() => null);
}

function failure(status: number, data: unknown, fallback: string) {
  const parsed = z.object({ error: z.string().max(500).optional(), ended: z.boolean().optional() }).safeParse(data);
  const message = parsed.success && parsed.data.error ? parsed.data.error
    : status === 404 ? "That Jam doesn’t exist any more." : status === 410 ? "This Jam has ended." : status === 403 ? "The host hasn’t allowed that." : fallback;
  return new JamError(message, status, status === 410 || (parsed.success && parsed.data.ended === true));
}

async function call(path: string, init: { data?: unknown; signal?: AbortSignal; timeoutMs?: number; method?: "GET" | "POST" } = {}, fetcher: typeof fetch = fetch) {
  const sentAt = Date.now();
  const signal = AbortSignal.any([...(init.signal ? [init.signal] : []), AbortSignal.timeout(init.timeoutMs ?? 30_000)]);
  const response = await fetcher(path, {
    method: init.method ?? (init.data === undefined ? "GET" : "POST"),
    credentials: "same-origin", mode: "cors", cache: "no-store", redirect: "error", signal,
    ...(init.data === undefined ? {} : { headers: { "content-type": "application/json" }, body: JSON.stringify(init.data) }),
  });
  return { response, data: await body(response), sentAt, receivedAt: Date.now() };
}

async function view(path: string, data: unknown, fallback: string, signal?: AbortSignal, fetcher?: typeof fetch): Promise<Timed<{ view: JamView }>> {
  const result = await call(path, { data, signal }, fetcher);
  if (!result.response.ok) throw failure(result.response.status, result.data, fallback);
  const parsed = jamViewSchema.safeParse(result.data);
  if (!parsed.success) throw new JamError("The Jam returned an unexpected response. Try again.", 502);
  return { view: parsed.data, sentAt: result.sentAt, receivedAt: result.receivedAt };
}

export const createJam = (name?: string, fetcher?: typeof fetch) => view("/api/jams", name ? { name } : {}, "The Jam could not start. Try again.", undefined, fetcher);
export const joinJam = (code: string, fetcher?: typeof fetch) => view("/api/jams/join", { code }, "That code didn’t work. Check it and try again.", undefined, fetcher);

export async function currentJam(fetcher?: typeof fetch): Promise<Timed<{ view: JamView | null }>> {
  const result = await call("/api/jams/current", {}, fetcher);
  if (!result.response.ok) throw failure(result.response.status, result.data, "Your Jam could not be checked.");
  const parsed = z.object({ jam: jamViewSchema.nullable() }).safeParse(result.data);
  if (!parsed.success) throw new JamError("The Jam returned an unexpected response.", 502);
  return { view: parsed.data.jam, sentAt: result.sentAt, receivedAt: result.receivedAt };
}

/** Long poll: resolves when the Jam changes, someone reacts after `seen`, or after the server's wait (~20s) with `unchanged`. */
export async function pollJam(id: string, since: number, signal: AbortSignal, seen?: number, fetcher?: typeof fetch): Promise<Timed<PollResult>> {
  const result = await call(`/api/jams/${encodeURIComponent(id)}?${new URLSearchParams({ since: String(since), wait: "1", ...(seen === undefined ? {} : { seen: String(seen) }) })}`, { signal, timeoutMs: 45_000 }, fetcher);
  if (!result.response.ok) throw failure(result.response.status, result.data, "The Jam couldn’t be reached.");
  const reacted = reactedSchema.safeParse(result.data).data?.reacted ?? [];
  const unchanged = unchangedSchema.safeParse(result.data);
  if (unchanged.success) return { kind: "unchanged", revision: unchanged.data.revision, serverNowMs: unchanged.data.serverNowMs, reacted, sentAt: result.sentAt, receivedAt: result.receivedAt };
  const parsed = jamViewSchema.safeParse(result.data);
  if (!parsed.success) throw new JamError("The Jam returned an unexpected response.", 502);
  return { kind: "view", view: parsed.data, reacted, sentAt: result.sentAt, receivedAt: result.receivedAt };
}

export async function leaveJam(id: string, fetcher?: typeof fetch) {
  const result = await call(`/api/jams/${encodeURIComponent(id)}/leave`, { data: {} }, fetcher);
  if (!result.response.ok && result.response.status !== 404 && result.response.status !== 410) throw failure(result.response.status, result.data, "You couldn’t leave the Jam. Try again.");
}

export async function endJam(id: string, fetcher?: typeof fetch) {
  const result = await call(`/api/jams/${encodeURIComponent(id)}/end`, { data: {} }, fetcher);
  if (!result.response.ok && result.response.status !== 404 && result.response.status !== 410) throw failure(result.response.status, result.data, "The Jam couldn’t be ended. Try again.");
}

export type QueueOp =
  | { op: "add"; trackIds: string[]; playNext?: boolean }
  | { op: "remove"; entryId: string }
  | { op: "move"; entryId: string; toIndex: number }
  | { op: "clear" }
  | { op: "replace"; trackIds: string[]; startIndex?: number };
export type PlaybackAction = { action: "play" | "pause" | "next" | "previous" | "ended" | "jump" | "seek"; positionMs?: number; entryId?: string };

/** The server's entry ids are numbers; the client keeps them as strings. */
const wireEntry = <T extends object>(value: T) => ("entryId" in value && typeof value.entryId === "string" ? { ...value, entryId: Number(value.entryId) } : value);

export const jamQueue = (id: string, op: QueueOp, fetcher?: typeof fetch) => view(`/api/jams/${encodeURIComponent(id)}/queue`, wireEntry(op), "The Jam queue couldn’t be changed.", undefined, fetcher);
export const jamPlayback = (id: string, action: PlaybackAction, fetcher?: typeof fetch) => view(`/api/jams/${encodeURIComponent(id)}/playback`, wireEntry(action), "The Jam couldn’t apply that. Try again.", undefined, fetcher);
export type JamSettings = { name?: string; guestsCanAdd?: boolean; guestsCanControl?: boolean; visitorsCanAdd?: boolean };
export const jamSettings = (id: string, settings: JamSettings, fetcher?: typeof fetch) =>
  view(`/api/jams/${encodeURIComponent(id)}/settings`, settings, "Jam settings couldn’t be saved.", undefined, fetcher);
/** Makes this device the one that plays the Jam's audio for the listener; an empty device id releases it. */
export const claimJamAudio = (id: string, deviceId: string, name: string, fetcher?: typeof fetch) =>
  view(`/api/jams/${encodeURIComponent(id)}/audio-device`, { deviceId, name }, "This device couldn’t take over the audio.", undefined, fetcher);
export const rotateJamCode = (id: string, fetcher?: typeof fetch) => view(`/api/jams/${encodeURIComponent(id)}/code`, { rotate: true }, "A new code couldn’t be made.", undefined, fetcher);
export async function reactInJam(id: string, emoji: string, from: string, fetcher?: typeof fetch) {
  const result = await call(`/api/jams/${encodeURIComponent(id)}/react`, { data: { emoji, from }, timeoutMs: 5000 }, fetcher);
  if (!result.response.ok) throw failure(result.response.status, result.data, "Your reaction didn’t get through.");
}
export const removeJamMember = (id: string, userId: string, fetcher?: typeof fetch) =>
  view(`/api/jams/${encodeURIComponent(id)}/members/${encodeURIComponent(userId)}/remove`, {}, "That person couldn’t be removed.", undefined, fetcher);

/** A look at a Jam before joining. */
export async function previewJam(code: string, signal?: AbortSignal, fetcher?: typeof fetch): Promise<JamPreview> {
  const result = await call(`/api/jams/preview/${encodeURIComponent(code)}`, { signal, timeoutMs: 10_000 }, fetcher);
  if (!result.response.ok) throw failure(result.response.status, result.data, "This invite couldn’t be checked.");
  const parsed = jamPreviewSchema.safeParse(result.data);
  if (!parsed.success) throw new JamError("The Jam returned an unexpected response.", 502);
  return parsed.data;
}

const visitPath = (code: string) => `/api/jams/visit/${encodeURIComponent(code)}`;

/** The Jam as someone without an account sees it. */
export async function visitJam(code: string, signal?: AbortSignal, fetcher?: typeof fetch): Promise<JamVisit> {
  const result = await call(visitPath(code), { signal, timeoutMs: 10_000 }, fetcher);
  if (!result.response.ok) throw failure(result.response.status, result.data, "The Jam couldn’t be reached.");
  const parsed = jamVisitSchema.safeParse(result.data);
  if (!parsed.success) throw new JamError("The Jam returned an unexpected response.", 502);
  return parsed.data;
}

const foundSchema = z.object({
  tracks: z.array(z.object({ id: z.string(), title: z.string(), artist: z.string(), artworkUrl: z.string().nullable() })),
  nextCursor: z.string().nullable(),
});
export type VisitorSearch = z.infer<typeof foundSchema>;

export async function searchVisitedJam(code: string, query: string, signal?: AbortSignal, fetcher?: typeof fetch): Promise<VisitorSearch> {
  const result = await call(`${visitPath(code)}/search?${new URLSearchParams({ q: query })}`, { signal, timeoutMs: 10_000 }, fetcher);
  const parsed = result.response.ok ? foundSchema.safeParse(result.data) : null;
  if (!parsed?.success) throw new JamError(result.response.status === 429 ? "That’s a lot of searching. Wait a moment." : "Search isn’t working right now.", result.response.status);
  return parsed.data;
}

export async function addToVisitedJam(code: string, name: string, trackId: string, fetcher?: typeof fetch) {
  const result = await call(`${visitPath(code)}/add`, { data: { name, trackId } }, fetcher);
  if (!result.response.ok) throw failure(result.response.status, result.data, "That song couldn’t be added.");
}
