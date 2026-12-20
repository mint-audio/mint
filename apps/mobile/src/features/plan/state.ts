// The member's plan, kept in one place for every page that asks.
import { useSyncExternalStore } from "react";
import { Linking } from "react-native";
import type { Billing, Missing } from "@mint/client/billing";
import type { Client } from "../../types";

type Plan = { billing: Billing | null; missing: Missing[] };
let state: Plan = { billing: null, missing: [] }, /** The payment somebody went to the browser for. */ paying = "";
const watchers = new Set<() => void>();
const watch = (watcher: () => void) => { watchers.add(watcher); return () => { watchers.delete(watcher); }; };
export const put = (next: Partial<Plan>) => { state = { ...state, ...next }; for (const watcher of watchers) watcher(); };
export const usePlan = () => useSyncExternalStore(watch, () => state, () => state);

/** Both at once. A Mint that is older than its plans has neither, and then nothing shows. */
export const load = (client: Client) => Promise.all([
  client.request<Billing>("/api/billing").then(billing => { if (billing?.plans) put({ billing }); }, () => {}),
  client.request<{ missing: Missing[] }>("/api/legal").then(answer => put({ missing: answer?.missing ?? [] }), () => {}),
]);
/** Back from the browser: looks at once whether something was paid or cancelled there. */
export async function settle(client: Client) {
  if (!paying) return;
  const session = paying; paying = "";
  put({ billing: await client.request<Billing>("/api/billing/refresh", "POST", session === "open" ? {} : { session }) });
}
/** Paying and cancelling happen on Stripe's page in the browser. No card ever goes through this app. */
export async function leave(client: Client, path: "checkout" | "portal", body: object) {
  const { url, session } = await client.request<{ url: string; session?: string }>(`/api/billing/${path}`, "POST", { ...body, app: true });
  paying = session ?? "open";
  await Linking.openURL(url);
}
