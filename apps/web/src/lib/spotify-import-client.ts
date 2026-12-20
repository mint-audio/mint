import {
  spotifyImportDetailSchema, spotifyImportOverviewSchema, spotifyImportStartSchema, spotifyImportUploadGrantSchema,
  type FileImport, type SpotifyImportDetail, type SpotifyImportOverview,
} from "@mint/client";
import * as z from "zod";

const BASE = "/api/spotify-import";
const ok = z.object({ ok: z.literal(true) });

export class SpotifyImportRequestError extends Error {}

async function call<T>(path: string, schema: z.ZodType<T>, init: RequestInit = {}): Promise<T> {
  let response: Response;
  try {
    response = await fetch(`${BASE}${path}`, {
      ...init, credentials: "same-origin",
      headers: init.body ? { "content-type": "application/json" } : undefined,
    });
  } catch { throw new SpotifyImportRequestError("Couldn't reach Mint. Check your connection and try again."); }
  const body: unknown = await response.json().catch(() => null);
  if (!response.ok) {
    const error = z.object({ error: z.string() }).safeParse(body);
    throw new SpotifyImportRequestError(error.success ? error.data.error : "That didn't work. Try again.");
  }
  const parsed = schema.safeParse(body);
  if (!parsed.success) throw new SpotifyImportRequestError("Mint returned an unexpected response. Try again.");
  return parsed.data;
}

const send = (method: string, data: unknown = {}) => ({ method, body: JSON.stringify(data) });
const id = (value: string) => z.uuid().parse(value);

/** Cookie-authenticated browser client for the one-time import API; the contract is shared with native. */
export const spotifyImportClient = {
  overview: (signal?: AbortSignal): Promise<SpotifyImportOverview> => call("", spotifyImportOverviewSchema, { signal }),
  detail: (importId: string, failedLimit?: number, signal?: AbortSignal): Promise<SpotifyImportDetail> =>
    call(`/${id(importId)}${failedLimit ? `?failedLimit=${Math.trunc(failedLimit)}` : ""}`, spotifyImportDetailSchema, { signal }),
  /** Signing in to a service, through its plugin. */
  start: (service: string) => call("/start", spotifyImportStartSchema, send("POST", { service })),
  /** Starts importing a playlist link, song lists or old plays at once, with no account involved. */
  bring: (what: { link: string } | FileImport) => call("/list", spotifyImportDetailSchema, send("POST", what)),
  select: (importId: string, sourceIds: string[], selected: boolean) =>
    call(`/${id(importId)}`, spotifyImportDetailSchema, send("PATCH", { sourceIds, selected })),
  confirm: (importId: string) => call(`/${id(importId)}/confirm`, spotifyImportDetailSchema, send("POST")),
  cancel: (importId: string) => call(`/${id(importId)}/cancel`, ok, send("POST")),
  pick: (itemId: string, trackId: string) => call(`/items/${id(itemId)}/source`, ok, send("POST", { trackId })),
  retry: (itemId: string) => call(`/items/${id(itemId)}/retry`, ok, send("POST")),
  retryAll: (importId: string) => call(`/${id(importId)}/retry`, ok, send("POST")),
  async upload(itemId: string, file: File) {
    const grant = await call(`/items/${id(itemId)}/upload`, spotifyImportUploadGrantSchema, send("POST"));
    if (file.size > grant.maxBytes) throw new SpotifyImportRequestError("That file is too large to upload.");
    const target = new URL(grant.url);
    if (target.username || target.password || (target.protocol !== "https:" && target.hostname !== "localhost" && target.hostname !== "127.0.0.1"))
      throw new SpotifyImportRequestError("Upload unavailable: ask your administrator to configure a secure HTTPS upload address, then try again.");
    let response: Response;
    try {
      response = await fetch(target.href, { method: "PUT", body: file, headers: { authorization: `Bearer ${grant.token}`, "content-type": file.type || "application/octet-stream" } });
    } catch { throw new SpotifyImportRequestError("The upload couldn't reach Mint. Try again."); }
    if (!response.ok) {
      const error = z.object({ error: z.string() }).safeParse(await response.json().catch(() => null));
      throw new SpotifyImportRequestError(error.success ? error.data.error : `The upload failed (${response.status}).`);
    }
  },
};
