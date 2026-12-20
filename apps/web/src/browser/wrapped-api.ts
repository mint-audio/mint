import { wrappedDelivery, type WrappedDelivery } from "@mint/client/wrapped";

export type WrappedAdmin = {
  settings: { autoEnabled: boolean };
  schedule: { year: number; from: string; through: string; buildOn: string; deliverOn: string };
  running: boolean;
  lastRun: { at: string; note: string | null } | null;
  counts: { members: number; ready: number; empty: number; delivered: number };
};

async function call<T>(path: string, body?: unknown): Promise<T> {
  const response = await fetch(path, {
    method: body === undefined ? "GET" : "POST", credentials: "same-origin", mode: "cors", cache: "no-store",
    ...(body === undefined ? {} : { headers: { "content-type": "application/json" }, body: JSON.stringify(body) }),
  });
  if (response.status === 401) window.dispatchEvent(new Event("mint:session-expired"));
  if (!response.ok) {
    const failure = await response.json().catch(() => null) as { error?: string } | null;
    throw new Error(failure?.error ?? `Request failed (${response.status})`);
  }
  return await response.json() as T;
}

export async function fetchWrapped(): Promise<WrappedDelivery | null> {
  return wrappedDelivery.parse(await call<unknown>("/api/wrapped")).wrapped;
}

export const fetchWrappedAdmin = () => call<WrappedAdmin>("/api/admin/wrapped");
export const setWrappedAuto = (autoEnabled: boolean) => call<unknown>("/api/admin/wrapped/settings", { autoEnabled });
export const runWrapped = (body: { action: "build" | "deliver" | "reset"; year?: number; from?: string; through?: string }) =>
  call<{ started?: boolean; removed?: number }>("/api/admin/wrapped/run", body);
