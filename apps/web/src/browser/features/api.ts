import { useSyncExternalStore } from "react";
import { currentFeatures, currentHost, currentVoice, FEATURE_GONE, featureLook, onFeatures } from "@mint/client/features";
import { useTheme } from "@/lib/theme";

/** The plugins that are features here, as the session last said. */
export const useFeatures = () => useSyncExternalStore(onFeatures, currentFeatures, currentFeatures);
/** The button that turns the singer down, if a plugin here brings it. */
export const useVoice = () => useSyncExternalStore(onFeatures, currentVoice, currentVoice);
/** The plugin that hosts the music, if there is one here. */
export const useHost = () => useSyncExternalStore(onFeatures, currentHost, currentHost);
export const useFeature = (id: string) => useFeatures().find((feature) => feature.id === id);

export class FeatureError extends Error {
  constructor(message: string, readonly status: number, /** The field of a form it is about. */ readonly field?: string) { super(message); }
  /** The feature was switched off or removed, or the page is gone. */
  get gone() { return this.status === 404; }
}

export async function featureRequest(path: string, method = "GET", body?: unknown, signal?: AbortSignal): Promise<unknown> {
  let response: Response;
  try {
    response = await fetch(path, { method, credentials: "same-origin", mode: "same-origin", cache: "no-store", signal,
      ...(body === undefined ? {} : { headers: { "content-type": "application/json" }, body: JSON.stringify(body) }) });
  } catch (error) {
    if (signal?.aborted) throw error;
    throw new FeatureError("Mint couldn’t be reached. Try again.", 0);
  }
  if (response.status === 401) window.dispatchEvent(new Event("mint:session-expired"));
  const answer = await response.json().catch(() => null) as { error?: unknown; field?: unknown } | null;
  if (response.ok) return answer;
  throw new FeatureError(typeof answer?.error === "string" ? answer.error : response.status === 404 ? FEATURE_GONE : "That didn’t work. Try again.", response.status, typeof answer?.field === "string" ? answer.field : undefined);
}

const WIDE = "(min-width: 1024px)";
const subscribeWidth = (changed: () => void) => { const query = window.matchMedia?.(WIDE); query?.addEventListener("change", changed); return () => query?.removeEventListener("change", changed); };
/** How the page looks here, which a plugin may draw its pictures for. */
export function useFeatureLook() {
  const { theme } = useTheme(), wide = useSyncExternalStore(subscribeWidth, () => !!window.matchMedia?.(WIDE).matches, () => false);
  return featureLook(theme, wide);
}
