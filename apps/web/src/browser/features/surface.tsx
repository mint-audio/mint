import { createContext, useContext, useState, useSyncExternalStore, type ReactNode } from "react";
import { albumPath, artistPath, pluginPath } from "@mint/client/links";
import { createFeatureRun, type FeatureHands, type FeatureRun } from "@mint/client/feature-run";
import { type Ask, type MintPlace, type Screen, type Sheet, type SongRef, type Tap } from "@mint/client/feature-ui";
import type { ActAbout, ActFrom, Feature } from "@mint/client/features";
import { usePlayer } from "@/components/app/player";
import { addToPlaylist, createPlaylist } from "@/components/app/playlists";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { Dialog } from "@/components/ui/interactive";
import { useToast } from "@/components/ui/toast";
import { copyText } from "@/lib/copy-text";
import type { PlayerItem } from "@/lib/player-protocol";
import { useImportStore } from "../imports";
import { pluginResult, resultSong } from "../find-music";
import { navigate, navigateInstead } from "../navigation";
import { featureRequest, useFeatureLook } from "./api";
import { Blocks } from "./blocks";

export const PLACES: Record<MintPlace, string> = { home: "/app", search: "/app/search", library: "/app/collection", liked: "/app/collection?tab=likes", settings: "/app/settings" };
/** The address of a page. Those for administrators are part of the admin portal. */
export const pageHref = (feature: Feature, page: string, item?: string) => feature.pages.find(({ id }) => id === page)?.admin ? `/app/manage?${new URLSearchParams({ tab: `plugin:${feature.id}`, page, ...(item ? { item } : {}) })}` : pluginPath(feature.id, page, item);
/** Where a tap leads, when it leads to a page: those are real links. */
export function tapHref(tap: Tap | undefined, feature: Feature): string | undefined {
  switch (tap?.do) {
    case "page": return pageHref(feature, tap.page, tap.item);
    case "open": return PLACES[tap.open];
    case "album": return albumPath(tap.id);
    case "artist": return artistPath(tap.id);
    default: return undefined;
  }
}

export const refItem = ({ track }: SongRef): PlayerItem | null => track ? { id: track.id, type: "track", title: track.title, artist: track.artist || undefined, album: track.album ?? undefined, thumb: track.thumb ?? undefined,
  albumId: track.albumId ?? undefined, artistId: track.artistId ?? undefined, duration: track.seconds ?? undefined, explicit: track.explicit || undefined } : null;
export const refSong = (ref: SongRef) => ref.found ? resultSong(pluginResult(ref.found)) : null;
const about = (ref: SongRef) => ({ query: `${ref.found?.title ?? ref.track?.title ?? ""} ${ref.found?.artist ?? ""}`.trim().slice(0, 100) });

/** Plays and queues songs of both kinds: those in the library at once, a plugin's as soon as Mint has them. */
export function useSongRefs() {
  const player = usePlayer(), store = useImportStore();
  const ready = async (ref: SongRef) => refItem(ref) ?? (store && refSong(ref) ? await store.ensurePlayable(refSong(ref)!, about(ref)) : null);
  const rest = async (refs: SongRef[], next = false) => { for (const ref of refs) { const item = await ready(ref).catch(() => null); if (item) await player?.enqueue([item], next); } };
  return {
    async play(refs: SongRef[], at: number) {
      if (!player?.ready || !refs[at]) return;
      const items = refs.map(refItem);
      if (items.every((item): item is PlayerItem => !!item)) { await player.command({ action: "items", items, index: at }); return; }
      if (refs.every(({ found }) => found)) { store?.play(refs.map((ref) => refSong(ref)!), at, (song) => ({ query: song.title }), true); return; }
      const first = await ready(refs[at]!);
      if (!first) throw new Error("That song isn’t available.");
      await player.command({ action: "items", items: [first], index: 0 });
      void rest(refs.slice(at + 1));
    },
    queue: (refs: SongRef[]) => rest(refs),
  };
}

type Surface = { feature: Feature; run: FeatureRun; inSheet?: boolean; /** Where the page is, for its tabs. */ current?: { page: string; item?: string } };
const SurfaceContext = createContext<Surface | null>(null);
/** The feature that the blocks around here belong to. */
export const useSurface = () => useContext(SurfaceContext)!;
/** Presses one thing: whether it waits, and what to call. */
export function usePress(key: string, tap: Tap | undefined) {
  const { run } = useSurface();
  const busy = useSyncExternalStore(run.subscribe, () => run.busy(key), () => false);
  return { busy, press: () => { if (tap) void run.press(key, tap); } };
}

/** Everything a feature can do from one place, with the questions and sheets it opens. */
export function FeatureSurface({ feature, from, about: subject, show, say, reload, children }: {
  feature: Feature; from: ActFrom; about?: ActAbout; show?: (screen: Screen) => void; /** Says it in a place of its own, not in a message of Mint's. */ say?: (message: string) => void; reload?: () => void; children: ReactNode;
}) {
  const { showToast } = useToast(), { play, queue } = useSongRefs(), look = useFeatureLook();
  const [sheet, setSheet] = useState<Sheet | null>(null), [question, setQuestion] = useState<{ ask: Ask; answer: (yes: boolean) => void } | null>(null);
  const answer = (yes: boolean) => { question?.answer(yes); setQuestion(null); };
  const ask = (next: Ask) => new Promise<boolean>((resolve) => setQuestion({ ask: next, answer: resolve }));
  const leave = (path: string, instead = false) => {
    setSheet(null);
    // A slow answer may come after one has gone on to another page, which stays.
    const { pathname, search } = window.location;
    if (instead && from.page && `${pathname}${search}` === pageHref(feature, from.page, from.item)) navigateInstead(path); else navigate(path);
  };
  const hands: FeatureHands = {
    feature, from, about: subject, look, request: featureRequest, ask, play, queue, sheet: setSheet, close: () => setSheet(null),
    say: (message, failed, open) => say && !failed && !open ? say(message) : showToast(message, failed ? "error" : "neutral", open && { label: "Open", onAction: open }),
    page: (page, item, instead) => leave(pageHref(feature, page, item), instead), open: (place) => leave(PLACES[place]), album: (id) => leave(albumPath(id)), artist: (id) => leave(artistPath(id)),
    web: (url) => void ask({ title: `Open ${new URL(url).hostname}?`, text: "This opens outside Mint, in a new tab.", yes: "Open" }).then((yes) => { if (yes) window.open(url, "_blank", "noopener,noreferrer"); }),
    async playlist(name, songs) { const { id } = await createPlaylist(name); await addToPlaylist(id, songs); window.dispatchEvent(new Event("mint:music-changed")); return () => navigate(`/app/collection/${encodeURIComponent(id)}`); },
    copy: copyText, link: (page, item) => `${window.location.origin}${pluginPath(feature.id, page, item)}`,
    show: (screen) => { setSheet(null); show?.(screen); }, reload: () => reload?.(),
  };
  const [held] = useState(() => { const box = { hands }; return { box, run: createFeatureRun(() => box.hands) }; });
  held.box.hands = hands;
  const value: Surface = { feature, run: held.run, current: from.page ? { page: from.page, item: from.item } : undefined };
  return <SurfaceContext.Provider value={value}>
    {children}
    {sheet && <SurfaceContext.Provider value={{ ...value, inSheet: true }}><Dialog open onOpenChange={(open) => { if (!open) setSheet(null); }} title={sheet.title} variant="sheet"><div className="feature-dialog mt-4"><Blocks blocks={sheet.blocks} /></div></Dialog></SurfaceContext.Provider>}
    {question && <ConfirmDialog open onOpenChange={(open) => { if (!open) answer(false); }} title={question.ask.title} description={question.ask.text ?? ""} confirmLabel={question.ask.yes ?? "Yes"} tone={question.ask.danger ? "danger" : "primary"} onConfirm={() => answer(true)} />}
  </SurfaceContext.Provider>;
}
