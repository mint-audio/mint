import { useEffect, useRef, useState } from "react";
import { newsAbout, onFeatureNews } from "@mint/client/features";
import { FeatureError, featureRequest } from "./api";

type Loaded<T> = { key: string; data?: T; error?: FeatureError };
/** What each page showed last, so that coming back shows it at once. */
const kept = new Map<string, unknown>();
let owner: string | undefined;
/** Whose pages these are. Somebody else in the same tab never sees them. */
export function featuresFor(member: string | undefined) {
  if (owner !== member) kept.clear();
  owner = member;
}
export const keep = (key: string, value: unknown) => { kept.delete(key); kept.set(key, value); if (kept.size > 30) kept.delete(kept.keys().next().value!); };

/**
 * Loads a part of a feature and again when the plugin says that it changed. What is shown stays until there is something
 * newer, also when loading fails. `key` says what it is, whatever the theme or the width of the window.
 */
export function useFeatureData<T>({ path, key, id, place, read, hold = false }: { path: string | null; key: string; id?: string; /** What the plugin calls it in its news. */ place: string; read: (body: unknown) => T; /** Keeps the last one while another is on its way. */ hold?: boolean }) {
  const [state, setState] = useState<Loaded<T>>(() => ({ key, data: kept.get(key) as T | undefined })), [round, setRound] = useState(0), [busy, setBusy] = useState(false);
  const reader = useRef(read);
  useEffect(() => { reader.current = read; });
  useEffect(() => {
    if (!path) return;
    const controller = new AbortController();
    setBusy(true);
    featureRequest(path, "GET", undefined, controller.signal).then((body) => {
      if (controller.signal.aborted) return;
      const data = reader.current(body);
      keep(key, data);
      setState({ key, data }); setBusy(false);
    }, (error: unknown) => {
      if (controller.signal.aborted) return;
      setState((old) => ({ key, data: old.key === key ? old.data : kept.get(key) as T | undefined, error: error instanceof FeatureError ? error : new FeatureError("That didn’t work. Try again.", 0) }));
      setBusy(false);
    });
    return () => controller.abort();
  }, [path, key, round]);
  useEffect(() => {
    let timer = 0;
    const stop = onFeatureNews((news) => {
      const mine = id ? newsAbout(news, id, place) : "missed" in news || "changed" in news && news.changed.includes(place);
      // Several at once are one reason to look.
      if (mine && !timer) timer = window.setTimeout(() => { timer = 0; setRound((value) => value + 1); }, 150);
    });
    // Nothing was heard while nobody looked.
    let left = Date.now();
    const back = () => { if (document.visibilityState === "hidden") left = Date.now(); else if (Date.now() - left > 20_000) setRound((value) => value + 1); };
    document.addEventListener("visibilitychange", back);
    return () => { stop(); window.clearTimeout(timer); document.removeEventListener("visibilitychange", back); };
  }, [id, place]);
  const mine = state.key === key, data = mine ? state.data : kept.get(key) as T | undefined ?? (hold ? state.data : undefined);
  return { data, error: mine ? state.error : undefined, busy, /** Nothing to show and nothing known yet. */ waiting: data === undefined && !(mine && state.error), reload: () => setRound((value) => value + 1),
    set: (next: T) => { keep(key, next); setState({ key, data: next }); } };
}
