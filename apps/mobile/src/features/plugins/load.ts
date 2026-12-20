// The parts of features as they were last seen, loaded again when a plugin says that something changed.
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { AppState } from "react-native";
import { currentFeatures, currentVoice, featureLook, FEATURE_GONE, newsAbout, onFeatureNews, onFeatures } from "@mint/client/features";
import { FEATURE_LATER } from "@mint/client/feature-run";
import type { Client } from "../../types";
import { useWide } from "../../hooks/useRoom";
import { worn } from "../../ui/theme";

export const useFeatures = () => useSyncExternalStore(onFeatures, currentFeatures, currentFeatures);
/** The button that turns the singer down, if a plugin here brings it. */
export const useVoice = () => useSyncExternalStore(onFeatures, currentVoice, currentVoice);
export const useFeature = (id: string | undefined) => useFeatures().find(feature => feature.id === id);
/** How the page looks here, which a plugin may draw its pictures for. */
export const useFeatureLook = () => featureLook(worn(), useWide());
export const isGone = (error: unknown) => (error as { status?: number } | undefined)?.status === 404;
export const says = (error: unknown) => error instanceof Error && error.message ? error.message : isGone(error) ? FEATURE_GONE : FEATURE_LATER;

/** What each page showed last, so that coming back shows it at once. One listener never sees another's. */
const memory = new WeakMap<Client, Map<string, unknown>>();
const keptBy = (client: Client) => { let kept = memory.get(client); if (!kept) memory.set(client, kept = new Map()); return kept; };
function keep(client: Client, key: string, value: unknown) {
  const kept = keptBy(client);
  kept.delete(key); kept.set(key, value);
  if (kept.size > 30) kept.delete(kept.keys().next().value!);
}
const AWAY_MS = 20_000;

/**
 * What is shown stays until there is something newer, also when loading fails. `key` says what it is, whatever the theme;
 * `place` is what the plugin calls it in its news. Pages and panels are also kept on the phone, for offline.
 */
export function useFeatureData<T>({ client, path, key, id, place, read, hold = false }: {
  client: Client; path: string | null; key: string; id?: string; place: string; read: (body: unknown) => T; /** Keeps the last one while another is on its way. */ hold?: boolean;
}) {
  const before = (): T | undefined => {
    const kept = keptBy(client).get(key) as T | undefined, saved = kept === undefined && path ? client.read<unknown>(`get:${path}`) : undefined;
    return kept ?? (saved === undefined ? undefined : read(saved));
  };
  const [state, setState] = useState<{ key: string; data?: T; error?: unknown }>(() => ({ key, data: before() })), [round, setRound] = useState(0), [busy, setBusy] = useState(false);
  const reader = useRef(read);
  reader.current = read;
  useEffect(() => {
    if (!path) return;
    const controller = new AbortController();
    setBusy(true);
    client.request<unknown>(path, "GET", undefined, controller.signal).then(body => {
      if (controller.signal.aborted) return;
      const data = reader.current(body);
      keep(client, key, data);
      setState({ key, data }); setBusy(false);
    }, (error: unknown) => {
      if (controller.signal.aborted) return;
      setState(old => ({ key, data: old.key === key ? old.data : keptBy(client).get(key) as T | undefined, error })); setBusy(false);
    });
    return () => controller.abort();
  }, [client, path, key, round]);
  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | undefined, left = Date.now();
    const again = () => setRound(value => value + 1);
    const stop = onFeatureNews(news => {
      const mine = id ? newsAbout(news, id, place) : "missed" in news || "changed" in news && news.changed.includes(place);
      // Several at once are one reason to look.
      if (mine && !timer) timer = setTimeout(() => { timer = undefined; again(); }, 150);
    });
    // Nothing was heard while the app was away.
    const app = AppState.addEventListener("change", now => { if (now === "background") left = Date.now(); else if (now === "active" && Date.now() - left > AWAY_MS) again(); });
    return () => { stop(); app.remove(); clearTimeout(timer); };
  }, [id, place]);
  const mine = state.key === key, data = mine ? state.data : before() ?? (hold ? state.data : undefined);
  return { data, error: mine ? state.error : undefined, busy, /** Nothing to show and nothing known yet. */ waiting: data === undefined && !(mine && state.error), reload: () => setRound(value => value + 1),
    set: (next: T) => { keep(client, key, next); setState({ key, data: next }); } };
}

/** True once something takes longer than a moment, so that quick pages never flash. */
export function useLate(waiting: boolean, after = 300) {
  const [late, setLate] = useState(false);
  useEffect(() => {
    if (!waiting) return setLate(false);
    const timer = setTimeout(() => setLate(true), after);
    return () => clearTimeout(timer);
  }, [waiting, after]);
  return waiting && late;
}
