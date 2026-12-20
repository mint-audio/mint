import * as z from "zod";
import { SOURCES, STAGES } from "@mint/core/stages";

const uuid = z.string().regex(/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i);
const track = z.object({
  id: uuid, title: z.string(), artist: z.string(), album: z.string().nullable(),
  year: z.number().int().nullable(), durationSec: z.number().int().nullable(),
  stage: z.enum(STAGES), progress: z.number().finite(), detail: z.string().nullable(),
  source: z.enum(SOURCES).nullable(), artworkUrl: z.string(), youtubeVideoId: z.string().nullable(),
  updatedAt: z.string(), explicit: z.boolean().optional(),
});
const entry = z.object({
  event: z.object({
    id: uuid, trackId: uuid, listenedMs: z.number().int().nonnegative(),
    completed: z.boolean(), createdAt: z.string().refine((value) => Number.isFinite(Date.parse(value))),
  }),
  track,
}).refine((value) => value.event.trackId === value.track.id);
const historyPage = z.object({ entries: z.array(entry).max(101) }).refine(
  (value) => new Set(value.entries.map((row) => row.event.id)).size === value.entries.length,
);
const preferences = z.object({ privateSession: z.boolean() });
const listenBrainz = z.object({ username: z.string().min(1).nullable(), refused: z.boolean() });
const success = z.object({ ok: z.literal(true) });
const errorBody = z.object({ error: z.string().min(1).max(500) });

export type ListenBrainz = z.infer<typeof listenBrainz>;
export type HistoryEntry = z.infer<typeof entry>;
export const HISTORY_PAGE_SIZE = 100;
export const HISTORY_MAX_PAGE = 10_000;

async function request(path: string, method: "GET" | "PUT" | "PATCH" | "DELETE", fetcher: typeof fetch, data?: object) {
  const response = await fetcher(path, {
    method, credentials: "same-origin", mode: "cors", cache: "no-store",
    redirect: "error", signal: AbortSignal.timeout(30_000),
    ...(data === undefined ? {} : { headers: { "content-type": "application/json" }, body: JSON.stringify(data) }),
  });
  if (response.status === 401 && typeof window !== "undefined") window.dispatchEvent(new Event("mint:session-expired"));
  const body: unknown = response.headers.get("content-type")?.toLowerCase().includes("application/json")
    ? await response.json().catch(() => null) : null;
  if (!response.ok) {
    const error = errorBody.safeParse(body);
    throw new Error(error.success ? error.data.error : `History request failed (${response.status}).`);
  }
  return body;
}

export async function fetchHistory(page: number, fetcher: typeof fetch = fetch) {
  if (!Number.isInteger(page) || page < 0 || page > HISTORY_MAX_PAGE) throw new Error("Invalid history page.");
  const result = historyPage.safeParse(await request(`/api/music/history?page=${page}`, "GET", fetcher));
  if (!result.success) throw new Error("Listening history returned an invalid response.");
  return result.data.entries;
}

export async function fetchHistoryPreferences(fetcher: typeof fetch = fetch) {
  const result = preferences.safeParse(await request("/api/music/preferences", "GET", fetcher));
  if (!result.success) throw new Error("Listening preferences returned an invalid response.");
  return result.data.privateSession;
}

export async function setHistoryPrivateSession(privateSession: boolean, fetcher: typeof fetch = fetch) {
  const result = preferences.safeParse(await request("/api/music/preferences", "PATCH", fetcher, { privateSession }));
  if (!result.success || result.data.privateSession !== privateSession) throw new Error("Private session change could not be confirmed.");
}

export async function deleteHistory(eventId: string | null, fetcher: typeof fetch = fetch) {
  if (eventId !== null && !uuid.safeParse(eventId).success) throw new Error("Invalid play ID.");
  const path = eventId === null ? "/api/music/history" : `/api/music/history/${encodeURIComponent(eventId)}`;
  if (!success.safeParse(await request(path, "DELETE", fetcher)).success) throw new Error("History deletion could not be confirmed.");
}

/** Reads the connected profile, connects the one a token belongs to, or disconnects with null. */
export async function listenBrainzAccount(token?: string | null, fetcher: typeof fetch = fetch) {
  const method = token === undefined ? "GET" : token === null ? "DELETE" : "PUT";
  const result = listenBrainz.safeParse(await request("/api/music/listenbrainz", method, fetcher, token ? { token } : undefined));
  if (!result.success || (token !== undefined && (result.data.username === null) !== (token === null))) {
    throw new Error("ListenBrainz settings returned an invalid response.");
  }
  return result.data;
}
