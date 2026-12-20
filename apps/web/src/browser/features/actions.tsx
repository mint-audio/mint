import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { askActions, canAct, currentFeatures, openActions, NONE_SAVED, savedOfAlbum, type ActAbout, type ActionOn, type Feature } from "@mint/client/features";
import type { AppTap } from "@mint/client/app-page";
import type { ActionMenuItem } from "@/components/app/action-menu";
import { useToast } from "@/components/ui/toast";
import { loadCollection } from "@/lib/browser-catalog";
import type { PlayerItem } from "@/lib/player-protocol";
import { apps } from "./apps";
import { featureRequest, useFeatures } from "./api";
import { FeatureSurface, useSurface } from "./surface";

type Asked = { n: number; feature: Feature; act: string; about: ActAbout };
let asked: Asked | null = null, count = 0;
const watching = new Set<() => void>();
/** A menu closes at once; what its entry started, with its questions and sheets, lives on here. */
const ask = (feature: Feature, act: string, about: ActAbout) => { asked = { n: ++count, feature, act, about }; for (const watcher of watching) watcher(); };
const subscribe = (watcher: () => void) => { watching.add(watcher); return () => { watching.delete(watcher); }; };

const entries = (features: readonly Feature[], kind: "song" | "album", id: string, title: string): (ActionMenuItem & { key: string })[] => canAct(kind, id)
  ? askActions(features, kind).map(({ feature, action }) => ({ key: `${feature.id}:${action.id}`, label: action.name, onSelect: () => ask(feature, action.id, { kind, id, title, ...(kind === "song" ? { songs: [id] } : {}) }) })) : [];
/** Entries that a page of a plugin takes from there, such as a mix of a playlist. Not in a Jam, where everybody hears one queue. */
export const openingItems = (features: readonly Feature[], on: ActionOn, about: AppTap["about"]): (ActionMenuItem & { key: string })[] => openActions(features, on)
  .map(({ feature, action }) => ({ key: `${feature.id}:${action.id}`, label: action.name, onSelect: () => void apps.tap(feature, { action: action.id, page: action.opens!, about }) }));
/** What features add to the menu of an album in the library. */
export const featureAlbumItems = (id: string, title: string): ActionMenuItem[] => entries(currentFeatures(), "album", id, title);

/** What features add to the menu of a song or an album, known before the menu opens. */
export function FeatureActions({ item, close, className }: { item: PlayerItem; close: () => void; className: string }) {
  const features = useFeatures();
  if (item.type !== "track" && item.type !== "album") return null;
  return entries(features, item.type === "track" ? "song" : "album", item.id, item.title).map(({ key, label, onSelect }) => <button key={key} role="menuitem" className={className} onClick={() => { close(); onSelect(); }}>{label}</button>);
}

const albumSongs = async (id: string, signal: AbortSignal) => /^(al_|[\da-f]{8}-)/i.test(id) ? (await loadCollection({ kind: "album", id }, signal)).map((song) => song.id)
  : savedOfAlbum(await featureRequest(`/api/music/catalog/ytmusic/album/${encodeURIComponent(id)}`, "GET", undefined, signal));
function Run({ act, n }: { act: string; n: number }) {
  const { run } = useSurface(), done = useRef(false);
  useEffect(() => { if (!done.current) { done.current = true; void run.press(`menu:${n}`, { do: "act", act }); } }, [run, act, n]);
  return null;
}
export function FeatureActionsHost() {
  const now = useSyncExternalStore(subscribe, () => asked, () => null), [ready, setReady] = useState<Asked | null>(null), { showToast } = useToast();
  useEffect(() => {
    if (!now) return;
    if (now.about.kind === "song") return setReady(now);
    const controller = new AbortController();
    // An album's songs, found as "Add to playlist" finds them.
    albumSongs(now.about.id!, controller.signal).then((songs) => songs.length ? setReady({ ...now, about: { ...now.about, songs: songs.slice(0, 100) } }) : showToast(NONE_SAVED),
      (error: unknown) => { if (!controller.signal.aborted) showToast(error instanceof Error ? error.message : "That didn’t work. Try again.", "error"); });
    return () => controller.abort();
  }, [now, showToast]);
  return ready && <FeatureSurface key={ready.n} feature={ready.feature} from={{ place: "menu" }} about={ready.about}><Run act={ready.act} n={ready.n} /></FeatureSurface>;
}
