import { useEffect, useRef } from "react";
import { appPath, appTime, songNow, type AppDo, type AppTap } from "@mint/client/app-page";
import { currentFeatures, usedFeatures } from "@mint/client/features";
import { artworkUrl } from "@mint/client/wrapped";
import { PageWash } from "@/components/app/page-wash";
import { PlaylistPickerHost } from "@/components/app/playlist-picker";
import { ToastProvider } from "@/components/ui/toast";
import { navigate } from "../navigation";
import type { BrowserRoute } from "../routes";
import { AppBar } from "./app-bar";
import { AppFrames, useAppServices } from "./app-frames";
import { AppPage } from "./app-page";
import { apps, sinceThen, useApps, type Services } from "./apps";
import { useFeature } from "./api";
import { tellApp, type AppWindow } from "./inside";
import { Said } from "./said";

/** What apps asked for while Mix was a part of Mint. They still do. */
type OldSource = { title: string } & ({ collection: { kind: string; id: string } } | { ids: string[] } | { seed: string });
/** What the phone app asks of this page. `apps/mobile/src/features/mix/bridge.ts` has the other side. */
type Ask = { open?: string; /** A page of a plugin. */ go?: { feature: string; page: string; item?: string }; tap?: { feature: string; tap: AppTap }; dj?: number; duck?: number;
  hear?: string; make?: OldSource; do?: "play" | "pause" | "next" | "previous" | "close" | "back"; seek?: number; shown?: boolean };
type Host = AppWindow & { mintMix?: (ask: Ask) => void };
const MIX = "mix";
const oldTap = (source: OldSource): AppTap => ({ action: "mix", page: MIX, about: {
  title: source.title.replace(/ mix$/, ""), ...("seed" in source ? { kind: "song", id: source.seed, songs: [source.seed] } : "ids" in source ? { kind: "queue", songs: source.ids }
    : source.collection.kind === "playlist" ? { kind: "playlist", id: source.collection.id } : { kind: "liked" }) } });

/** The app has the player, the menus of songs and the files. */
const services: Partial<Services> = {
  play: (play) => { if ("song" in play) tellApp({ song: { id: play.song.id, title: play.song.title, artist: play.song.artist, album: play.song.album ?? undefined, thumb: play.song.art ? artworkUrl(play.song.id) : undefined } }); else tellApp({ play }); },
  open: (open) => tellApp(open.to === "playlist" ? { playlist: { id: open.id, title: open.title ?? "" } } : { open }),
  menu: (song) => tellApp({ menu: song }),
  save: (address, path, name) => { const old = /^mixes\/([\da-f-]{36})\/sound\/(\d+)\.m4a$/.exec(path); tellApp({ ...(old ? { save: { id: old[1], revision: Number(old[2]), title: name.replace(/\.m4a$/, "") } } : {}), file: { address, name } }); },
  assistant: null,
};

/** Pages of a plugin as a page of the phone app: the app has the navigation, the lock screen and every other song. */
export function PluginInApp({ route }: { route: BrowserRoute }) {
  return <ToastProvider><div className="app-shell relative grid h-dvh grid-rows-[minmax(0,1fr)_auto] bg-bg">
    <div className="relative flex min-h-0 min-w-0 flex-col overflow-hidden bg-surface md:col-span-2"><PageWash page="mix" />
      <main id="listening-content" className="listening-content relative min-h-0 flex-1 overflow-y-auto">{route.kind === "plugin" ? <Page id={route.id} page={route.page} item={route.item} /> : <Gone />}</main><AppFrames /></div>
    <Line />
  </div><PlaylistPickerHost /></ToastProvider>;
}
const Gone = () => <Said title="This plugin isn’t on this server any more."><button type="button" className="min-h-11 rounded-full bg-white/10 px-5 font-semibold" onClick={() => tellApp({ leave: true })}>Go back</button></Said>;
function Page({ id, page, item }: { id: string; page: string; item?: string }) {
  const feature = useFeature(id);
  return feature?.on ? <AppPage feature={feature} place={{ page, item }} /> : <Gone />;
}

/** The bar, and everything the two sides tell each other. */
function Line() {
  const { playing } = useApps(), hosted = useAppServices(services), now = playing?.now ?? null, feature = playing?.feature;
  useEffect(() => {
    apps.inside = true;
    const find = (id: string) => usedFeatures(currentFeatures()).find((one) => one.id === id);
    const tap = (id: string, tap: AppTap) => { const feature = find(id); if (feature) void apps.tap(feature, tap); };
    const act = (act: AppDo) => apps.act(act);
    const ask = ({ open, go, tap: tapped, dj, duck, hear, make, do: action, seek, shown }: Ask) => {
      if (shown !== undefined) apps.draw(shown);
      if (duck !== undefined) apps.duck(duck);
      if (seek !== undefined) act({ do: "seek", at: seek });
      if (dj !== undefined) void apps.dj(8000).then((set) => tellApp({ dj, set }));
      if (tapped) tap(tapped.feature, tapped.tap); else if (make) tap(MIX, oldTap(make));
      // An app from before asked Mint for a mix itself, and now wants to hear it.
      else if (hear) tap(MIX, { action: "open", page: MIX, about: { kind: "queue", id: hear, title: "" } });
      else if (go) navigate(appPath(go.feature, go)); else if (open !== undefined) navigate(appPath(MIX, { page: MIX, item: open || undefined }));
      if (action === "back") void apps.back().then((did) => { if (!did) tellApp({ leave: true }); });
      else if (action) act({ do: action });
    };
    (window as Host).mintMix = ask;
    tellApp({ ready: true });
    return () => { delete (window as Host).mintMix; };
  }, []);
  // Places in the sound are compared by the app's own clock, so this says one only when something changes.
  const song = now && songNow(now.songs, appTime(now, sinceThen(playing!.since)));
  const shown = song ? { title: song.title, artist: song.artist, art: song.art ? artworkUrl(song.id) : "" } : null, file = now?.file && /^mixes\/([\da-f-]{36})\/sound\/(\d+)\.m4a$/.exec(now.file);
  const state = JSON.stringify(now ? {
    sound: { feature, id: now.id, page: now.page, item: now.item, title: now.title, length: now.length, playing: now.playing, file: now.file, song: shown },
    ...(feature === MIX && file ? { mix: { id: now.id, revision: Number(file[2]), title: now.title, length: now.length, playing: now.playing, song: shown } } : {}),
  } : { sound: null, mix: null });
  const said = useRef("");
  useEffect(() => {
    const tell = () => { const { playing } = apps.get(); tellApp({ ...JSON.parse(state) as object, at: playing ? appTime(playing.now, sinceThen(playing.since)) : 0 }); };
    if (said.current !== state) { said.current = state; tell(); }
    return apps.jumped(tell);
  }, [state]);
  return <>{now ? <AppBar feature={feature!} now={now} /> : <span />}{hosted}</>;
}
