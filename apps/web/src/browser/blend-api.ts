import * as z from "zod";
import { blendListSchema, blendPreviewSchema, blendViewSchema, type BlendPreview, type BlendSummary, type BlendView } from "./blend-state";

export class BlendError extends Error {
  constructor(message: string, readonly status: number) { super(message); }
}

export const BLENDS_CHANGED = "mint:blends-changed";
const changed = () => { if (typeof window !== "undefined") window.dispatchEvent(new Event(BLENDS_CHANGED)); };

async function body(response: Response): Promise<unknown> {
  if (!response.headers.get("content-type")?.toLowerCase().includes("application/json")) return null;
  return response.json().catch(() => null);
}

function failure(status: number, data: unknown, fallback: string) {
  const parsed = z.object({ error: z.string().max(500).optional() }).safeParse(data);
  const message = parsed.success && parsed.data.error ? parsed.data.error
    : status === 404 ? "That Blend doesn’t exist or the invite link has changed."
    : status === 409 ? "This Blend is full or can’t take new members." : status === 410 ? "That invite link has expired." : fallback;
  return new BlendError(message, status);
}

async function call(path: string, init: { data?: unknown; signal?: AbortSignal } = {}, fetcher: typeof fetch = fetch) {
  const response = await fetcher(path, {
    method: init.data === undefined ? "GET" : "POST", credentials: "same-origin", cache: "no-store", redirect: "error",
    signal: AbortSignal.any([...(init.signal ? [init.signal] : []), AbortSignal.timeout(30_000)]),
    ...(init.data === undefined ? {} : { headers: { "content-type": "application/json" }, body: JSON.stringify(init.data) }),
  });
  return { response, data: await body(response) };
}

async function view(path: string, data: unknown, fallback: string, signal?: AbortSignal, fetcher?: typeof fetch): Promise<BlendView> {
  const { response, data: payload } = await call(path, { data, signal }, fetcher);
  if (!response.ok) throw failure(response.status, payload, fallback);
  const parsed = blendViewSchema.safeParse(payload);
  if (!parsed.success) throw new BlendError("The Blend returned an unexpected response. Try again.", 502);
  if (data !== undefined) changed();
  return parsed.data;
}

const id = encodeURIComponent;
export const createBlend = (fetcher?: typeof fetch) => view("/api/blends", {}, "Your Blend couldn’t be created. Try again.", undefined, fetcher);
export const joinBlend = (code: string, fetcher?: typeof fetch) => view("/api/blends/join", { code }, "That Blend couldn’t be joined. Try again.", undefined, fetcher);
export const getBlend = (blendId: string, signal?: AbortSignal, fetcher?: typeof fetch) => view(`/api/blends/${id(blendId)}`, undefined, "The Blend couldn’t be loaded.", signal, fetcher);
export const refreshBlend = (blendId: string, fetcher?: typeof fetch) => view(`/api/blends/${id(blendId)}/refresh`, {}, "The Blend couldn’t be refreshed. Try again.", undefined, fetcher);
export const renameBlend = (blendId: string, name: string, fetcher?: typeof fetch) => view(`/api/blends/${id(blendId)}/rename`, { name }, "The Blend couldn’t be renamed.", undefined, fetcher);
export const rotateBlendCode = (blendId: string, fetcher?: typeof fetch) => view(`/api/blends/${id(blendId)}/code`, { rotate: true }, "A new invite link couldn’t be made.", undefined, fetcher);

export async function leaveBlend(blendId: string, fetcher?: typeof fetch) {
  const { response, data } = await call(`/api/blends/${id(blendId)}/leave`, { data: {} }, fetcher);
  if (!response.ok && response.status !== 404) throw failure(response.status, data, "You couldn’t leave the Blend. Try again.");
  changed();
}

export async function listBlends(signal?: AbortSignal, fetcher?: typeof fetch): Promise<BlendSummary[]> {
  const { response, data } = await call("/api/blends", { signal }, fetcher);
  if (!response.ok) throw failure(response.status, data, "Your Blends couldn’t be loaded.");
  const parsed = blendListSchema.safeParse(data);
  if (!parsed.success) throw new BlendError("Blends returned an unexpected response.", 502);
  return parsed.data.blends;
}

export async function previewBlend(code: string, signal?: AbortSignal, fetcher?: typeof fetch): Promise<BlendPreview> {
  const { response, data } = await call(`/api/blends/preview/${id(code)}`, { signal }, fetcher);
  if (!response.ok) throw failure(response.status, data, "That invite couldn’t be checked.");
  const parsed = blendPreviewSchema.safeParse(data);
  if (!parsed.success) throw new BlendError("The invite returned an unexpected response.", 502);
  return parsed.data;
}
