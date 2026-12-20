import type { Client, Track } from "../types";

export type Session = { server: string; token: string; expiresAt: string; user: Client["user"] };

export function origin(input: string) {
  const address = input.trim();
  if (!address) throw new Error("Enter your Mint server address.");
  const url = new URL(address.includes("://") ? address : `https://${address}`);
  if (url.username || url.password || url.search || url.hash || url.pathname !== "/" ||
      (url.protocol !== "https:" && !(url.protocol === "http:" && ["localhost", "127.0.0.1", "10.0.2.2"].includes(url.hostname)))) {
    throw new Error("Use the HTTPS address of your Mint server, without a path.");
  }
  return url.origin;
}

/** Hears what a plan doesn't include, whichever page asked for it. */
export const upgrades: { heard?(perk: string): void } = {};

export class HttpError extends Error {
  readonly status: number;
  /** The field of a form it is about. */ readonly field?: string;
  constructor(status: number, message: string, field?: string) {
    super(message);
    this.status = status;
    this.field = field;
  }
}

/**
 * Nothing that could answer for Mint did: no connection, or a proxy in front of a stopped or restarting server
 * (502-504, and Cloudflare's own 520-530). Any other status, 500 included, is Mint's answer.
 */
export function unreachable(error: unknown) {
  if (!(error instanceof HttpError)) return true;
  const { status } = error;
  return (status >= 502 && status <= 504) || (status >= 520 && status <= 530);
}

export async function send<T>(server: string, path: string, method = "GET", data?: unknown, token?: string, signal?: AbortSignal): Promise<T> {
  const url = new URL(path, server);
  if (url.origin !== server || !url.pathname.startsWith("/api/") || url.pathname.startsWith("/api/admin/")) {
    throw new Error("Invalid listener endpoint.");
  }
  const form = data instanceof FormData;
  const controller = new AbortController();
  const timeout = setTimeout(() => controller.abort(), form ? 120000 : 25000);
  const cancel = () => controller.abort();
  signal?.addEventListener("abort", cancel);
  try {
    if (signal?.aborted) cancel();
    const response = await fetch(url.href, {
      method, credentials: "omit", redirect: "error", signal: controller.signal,
      headers: {
        ...(token ? { Authorization: `Bearer ${token}` } : { Origin: server }),
        ...(data !== undefined && !form ? { "Content-Type": "application/json" } : {}),
      },
      body: form ? data : JSON.stringify(data),
    });
    if (response.status === 204) return undefined as T;
    const body = await response.json().catch(() => null);
    if (!response.ok) {
      if (response.status === 402 && typeof body?.upgrade === "string") upgrades.heard?.(body.upgrade);
      throw new HttpError(response.status, typeof body?.error === "string" ? body.error :
        Object.values(body?.fieldErrors ?? {}).join(" ") || `Mint returned ${response.status}.`, typeof body?.field === "string" ? body.field : undefined);
    }
    if (body === null) throw new HttpError(502, "This server did not return Mint data.");
    return body as T;
  } finally {
    clearTimeout(timeout);
    signal?.removeEventListener("abort", cancel);
  }
}

export type Changes = Record<string, boolean>;

// A later tap supersedes an earlier intent, even while its request is in flight.
export function likeOutbox(storage: Pick<Client, "read" | "write">, put: (id: string, on: boolean) => Promise<void>,
  refused: (id: string, on: boolean) => void) {
  const pending = () => storage.read<Changes>("pendingLikes") ?? {};
  let flushing: Promise<void> | undefined;
  async function drain() {
    for (;;) {
      const entry = Object.entries(pending())[0];
      if (!entry) return;
      const [id, on] = entry;
      let failed = false;
      try {
        await put(id, on);
      } catch (error) {
        if (!(error instanceof HttpError) || error.status >= 500 || [401, 408, 429].includes(error.status)) return;
        failed = true;
      }
      const rest = pending();
      if (rest[id] === on) {
        delete rest[id];
        storage.write("pendingLikes", rest);
        if (failed) refused(id, on);
      }
    }
  }
  return {
    pending,
    set(id: string, on: boolean) { storage.write("pendingLikes", { ...pending(), [id]: on }); },
    flush() { return flushing ??= drain().finally(() => { flushing = undefined; }); },
  };
}

export function offlineSearch(tracks: Track[], query: string) {
  const words = query.trim().toLowerCase().split(/\s+/);
  return tracks.filter(t => words.every(word => [t.title, t.artist, t.album].join(" ").toLowerCase().includes(word)));
}
