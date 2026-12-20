// What a page, a panel, a card or a menu entry of a feature can do on this phone.
import React, { createContext, useContext, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { Alert, Linking, Platform, Share, View } from "react-native";
import { pluginPath } from "@mint/client/links";
import { createFeatureRun, tapWorksOffline, type FeatureHands, type FeatureRun } from "@mint/client/feature-run";
import type { Ask, MintPlace, Screen, SongRef, Tap } from "@mint/client/feature-ui";
import { featurePageName, FEATURE_OFFLINE, type ActAbout, type ActFrom, type Feature } from "@mint/client/features";
import type { Route, ScreenProps, Track } from "../../types";
import type { ImportStore } from "../../services/catalog";
import { PageMoves } from "../../ui/pageHeader";
import { Sheet, useSheet } from "../../ui/sheets";
import { importSong, useImportStore } from "../catalog/imports";
import { providerSong, type Item } from "../discover/data";
import { addSongs, playlists } from "../library/data";
import { Blocks } from "./blocks";
import { useFeatureLook } from "./load";

const PLACES: Record<MintPlace, Route> = { home: { kind: "home" }, search: { kind: "search" }, library: { kind: "library" }, liked: { kind: "likes", title: "Liked Songs" }, settings: { kind: "settings", title: "Settings" } };
export const featureRoute = (feature: Feature, page: string, item?: string): Route => ({ kind: "plugin", id: feature.id, page, item, title: feature.pages.length > 1 ? featurePageName(feature, page) ?? feature.name : feature.name });

export const refTrack = ({ track }: SongRef): Track | null => track ? { id: track.id, title: track.title, artist: track.artist, album: track.album ?? undefined, thumb: track.thumb ?? undefined, duration: track.seconds ? track.seconds * 1000 : undefined,
  artistId: track.artistId ?? undefined, albumId: track.albumId ?? undefined, explicit: track.explicit } : null;
/** A plugin's own song, as search shows it. */
export const refSong = (ref: SongRef) => ref.found ? providerSong(ref.found as unknown as Item, { query: `${ref.found.title} ${ref.found.artist ?? ""}`.trim().slice(0, 100) }) : null;

/** Plays and queues songs of both kinds: those in the library at once, a plugin's as soon as Mint has them. */
function songHands(screen: ScreenProps, store: ImportStore | null) {
  const ready = async (ref: SongRef) => {
    const song = refSong(ref);
    return refTrack(ref) ?? (store && song?.context ? await store.ensurePlayable(importSong(song), song.context) as Track : null);
  };
  const rest = async (refs: SongRef[]) => { for (const ref of refs) { const track = await ready(ref).catch(() => null); if (track) screen.player.enqueue(track); } };
  return {
    async play(refs: SongRef[], at: number) {
      const tracks = refs.map(refTrack);
      if (tracks.every((track): track is Track => !!track)) {
        const here = screen.offline ? tracks.filter(({ id }) => screen.downloads.some(track => track.id === id)) : tracks;
        if (!here.length) return screen.notify("Choose a downloaded song.");
        return screen.player.play(here, Math.max(0, here.findIndex(({ id }) => id === tracks[at]?.id)));
      }
      if (screen.offline) return screen.notify(FEATURE_OFFLINE);
      const songs = refs.map(refSong);
      if (store && songs.every(song => song?.context)) return store.play(songs.map(song => importSong(song!)), at, song => ({ query: song.title }), true);
      const first = refs[at] && await ready(refs[at]);
      if (!first) throw new Error("That song isn’t available.");
      screen.player.play([first]);
      void rest(refs.slice(at + 1));
    },
    queue: rest,
  };
}

export const ask = ({ title, text, yes = "Yes", danger }: Ask) => new Promise<boolean>(resolve => Alert.alert(title, text,
  [{ text: "Cancel", style: "cancel", onPress: () => resolve(false) }, { text: yes, style: danger ? "destructive" : "default", onPress: () => resolve(true) }], { cancelable: true, onDismiss: () => resolve(false) }));
/** A computer has a clipboard. A phone's own sheet offers copying beside everything else, and says itself what happened. */
async function copy(text: string) {
  if (Platform.OS === "web") return navigator.clipboard.writeText(text).then(() => true, () => false);
  await Share.share({ message: text });
  return null;
}

type Moves = React.ContextType<typeof PageMoves>;
type Where = { feature: Feature; from: ActFrom; about?: ActAbout; show?: (screen: Screen) => void; /** Says it in a place of its own, not in a message of Mint's. */ say?: (message: string) => void; reload?: () => void };
type Surface = { screen: ScreenProps; feature: Feature; run: FeatureRun; inSheet?: boolean; /** Where the page is, for its tabs. */ current?: { page: string; item?: string }; /** Changes the page that is open, for its tabs. */ turn?: (page: string, item?: string) => void };
const SurfaceContext = createContext<Surface | null>(null);
/** The feature that the blocks around here belong to. */
export const useSurface = () => useContext(SurfaceContext)!;

/** Makes what runs a feature's buttons. `now` is asked each time, so a long wait ends on the page as it is then. */
function makeRun(now: () => Where & { screen: ScreenProps; open: ReturnType<typeof useSheet>; store: ImportStore | null; look: string; moves: Moves }) {
  let shown = false;
  const run: FeatureRun = createFeatureRun((): FeatureHands => {
    const { screen, open, store, look, moves, feature, from, about, show, say, reload } = now(), { client, go } = screen;
    const close = () => { if (shown) open(null); shown = false; };
    return {
      feature, from, about, look, ask, copy, close, offline: screen.offline, ...songHands(screen, store),
      request: (path, method, body) => client.request(path, method, body),
      say: (message, failed, onOpen) => say && !failed && !onOpen ? say(message) : screen.notify(message, onOpen, "Open"),
      page: (page, item, instead) => { close(); const to = featureRoute(feature, page, item); if (instead && from.page && moves) moves.instead(to); else go(to); }, open: place => { close(); go(PLACES[place]); },
      album: id => { close(); go({ kind: "album", id }); }, artist: id => { close(); go({ kind: "artist", id }); },
      web: url => void ask({ title: `Open ${/^https:\/\/([^/?#]+)/i.exec(url)?.[1] ?? "this page"}?`, text: "This opens outside Mint, in your browser.", yes: "Open" }).then(yes => { if (yes) void Linking.openURL(url).catch(() => screen.notify("Couldn’t open your browser.")); }),
      async playlist(name, songs) {
        const { id } = await client.request<{ id: string }>(playlists, "POST", { title: name, description: "" });
        await addSongs(client, id, songs);
        return () => go({ kind: "playlist", id, title: name });
      },
      link: (page, item) => `${client.server}${pluginPath(feature.id, page, item)}`,
      sheet: sheet => { shown = true; open(done => <SurfaceContext.Provider value={{ screen, feature, run, inSheet: true }}><Sheet title={sheet.title} close={() => { shown = false; done(); }} tall={sheet.blocks.some(({ kind }) => kind === "form")}>
        <View style={{ paddingHorizontal: 20, paddingTop: 8, paddingBottom: 12 }}><Blocks blocks={sheet.blocks} /></View></Sheet></SurfaceContext.Provider>); },
      show: next => { close(); show?.(next); }, reload: () => reload?.(),
    };
  });
  return run;
}

function useRun(where: Where & { screen: ScreenProps }) {
  const open = useSheet(), store = useImportStore(), look = useFeatureLook(), moves = useContext(PageMoves), live = useRef({ ...where, open, store, look, moves });
  live.current = { ...where, open, store, look, moves };
  return useState(() => makeRun(() => live.current))[0];
}

/** Everything a feature can do from one place. */
export function FeatureSurface({ children, turn, ...where }: Where & { screen: ScreenProps; turn?: Surface["turn"]; children: ReactNode }) {
  const { screen, feature, from } = where, run = useRun(where);
  return <SurfaceContext.Provider value={{ screen, feature, run, turn, current: from.page ? { page: from.page, item: from.item } : undefined }}>{children}</SurfaceContext.Provider>;
}
/** For a menu, which closes as soon as something is picked; the rest of it goes on without one. */
export function useDetachedRun(screen: ScreenProps) {
  const open = useSheet(), store = useImportStore(), look = useFeatureLook();
  return (where: Where, act: string) => void makeRun(() => ({ ...where, screen, open, store, look, moves: null })).press(act, { do: "act", act });
}

/** Presses one thing: whether it waits, whether it has to wait for a connection, and what to call. */
export function usePress(key: string, tap: Tap | undefined) {
  const { run, screen } = useSurface(), busy = useSyncExternalStore(run.subscribe, () => run.busy(key), () => false), away = screen.offline && !!tap && !tapWorksOffline(tap);
  return { busy, away, press: () => { if (away) screen.notify(FEATURE_OFFLINE); else if (tap) void run.press(key, tap); } };
}
