import { useSyncExternalStore } from "react";
import { APP_PAGE, appPath, callAddress, readAsked, readSet, readTold, type AppDo, type AppHello, type AppLook, type AppOpen, type AppPlace, type AppPlay, type AppPlaying, type AppSong, type AppTap, type Asked } from "@mint/client/app-page";
import { currentFeatures, djFeature, featureOpenPath, onFeatures, readOpen, type Feature } from "@mint/client/features";
import { coverUrls } from "@mint/client/library";
import { pictureUrl } from "@mint/client/picture";
import { artworkUrl } from "@mint/client/wrapped";
import { fetchCatalog } from "@/lib/browser-catalog";
import { drawnCover } from "@/lib/covers";
import { copyText } from "@/lib/copy-text";
import { lyricLines, lyricsSchema } from "@/lib/lyrics";
import { musicRequest, type CollectionList } from "@/lib/music-client";
import { wornTheme } from "@/lib/theme";
import { likesStore } from "@/components/app/likes-store";
import { editablePlaylists } from "@/components/app/playlists";
import { navigate } from "../navigation";
import { FeatureError, featureRequest } from "./api";

/** What only a part of the page can do: say something, ask something, play something. */
export type Services = {
  toast(text: string, tone: "neutral" | "success" | "error", button?: { label: string; onAction: () => void }): void;
  confirm(question: Extract<Asked, { ask: "confirm" }>): Promise<boolean>;
  like(song: { id: string; title: string }): Promise<boolean>;
  menu(song: AppSong, x: number, y: number): void; add(title: string, songs: string[]): void; play(play: AppPlay): void; open(open: AppOpen): void;
  save(address: string, path: string, name: string): void; assistant: ((text: string) => void) | null;
};
export type AppFrameView = { key: string; feature: string; src: string; ready: boolean; covering: boolean; error: string };
export type AppsView = { frames: readonly AppFrameView[]; shown: { key: string; feature: string; place: AppPlace } | null; playing: { key: string; feature: string; now: AppPlaying; since: number } | null; wash: Readonly<Record<string, { song: string } | { colors: [string, string, string] } | null>> };

/** Covers and other pictures Mint named to a page. It gets no others, so nothing can be told to somebody through an address. */
const pictures = new Set<string>();
const SLOW = 20_000, TAPPED = 60_000;

// ----- what Mint wears ------------------------------------------------------------------------------------------

const drawn = new Map<string, Blob>();
async function currentLook(): Promise<AppLook> {
  const root = document.documentElement, attributes = Object.fromEntries([...root.attributes].map(({ name, value }) => [name, value]));
  const styles = [...document.querySelectorAll<HTMLStyleElement>("head style")].map((style) => style.textContent ?? "");
  const found = new Set([...styles, attributes.style ?? ""].flatMap((text) => text.match(/blob:[^)"'\s]+/g) ?? []));
  await Promise.all([...found].filter((url) => !drawn.has(url)).map(async (url) => { try { drawn.set(url, await (await fetch(url)).blob()); } catch { /* the theme took it back */ } }));
  return { attributes, styles, sheets: [...document.querySelectorAll<HTMLLinkElement>('link[rel="stylesheet"]')].map(({ href }) => href), pictures: Object.fromEntries([...found].flatMap((url) => drawn.has(url) ? [[url, drawn.get(url)!]] : [])) };
}

const keptKey = (feature: string, name: string) => `mint:app:${feature}:${name}`;
function kept(feature: string): Record<string, string> {
  const found: Record<string, string> = {}, start = keptKey(feature, "");
  try {
    for (let n = 0; n < localStorage.length; n++) {
      const key = localStorage.key(n)!;
      // Mix kept its choices under a name of its own before it was a plugin.
      if (feature === "mix" && key.startsWith("mint:mix:")) found[key.slice(9)] ??= localStorage.getItem(key)!;
      if (key.startsWith(start)) found[key.slice(start.length)] = localStorage.getItem(key)!;
    }
  } catch { /* nothing is remembered here */ }
  return found;
}
function keep(feature: string, name: string, value: string | null) {
  try {
    const key = keptKey(feature, name);
    if (value === null) { localStorage.removeItem(key); if (feature === "mix") localStorage.removeItem(`mint:mix:${name}`); return; }
    if (localStorage.getItem(key) === null && Object.keys(kept(feature)).length >= 200) return;
    localStorage.setItem(key, value);
  } catch { /* it works without */ }
}

/** One page with code of a plugin's own. It lives on while other pages show, because it may make the sound. */
class Frame {
  port: MessagePort | null = null;
  media = "";
  tapped = -Infinity;
  private count = 0;
  private waiting = new Map<number, (value: unknown) => void>();
  private later: (() => void)[] = [];
  private renew = 0;
  private slow = 0;
  stale = false;
  constructor(readonly store: Apps, readonly feature: Feature, readonly page: string, readonly key: string) {}

  async load(inside: boolean) {
    window.clearTimeout(this.slow);
    this.slow = window.setTimeout(() => this.store.change(this.key, { error: "This page is taking too long." }), SLOW);
    try {
      const open = await this.open(), file = open.pages[this.page];
      if (!file) throw new FeatureError("This page isn’t here any more.", 404);
      // An app from before pages of plugins shows nothing but this address.
      const alias = inside && this.feature.id === "mix" ? open.files.replace("/api/features/mix/app/", "/app/mix/~app/") : open.files;
      this.files = open.files;
      this.store.change(this.key, { src: alias + file, error: "" });
    } catch (error) { window.clearTimeout(this.slow); this.store.change(this.key, { error: error instanceof Error ? error.message : "That didn’t work. Try again." }); }
  }
  private files = "";
  private async open() {
    const open = readOpen(this.feature.id, await featureRequest(featureOpenPath(this.feature.id)));
    if (!open) throw new FeatureError("That didn’t work. Try again.", 0);
    this.media = open.media;
    window.clearTimeout(this.renew);
    this.renew = window.setTimeout(() => void this.again(), open.seconds * 500);
    if (this.files && this.files !== open.files) this.stale = true;
    return open;
  }
  async again() { await this.open().catch(() => undefined); this.tell("media", this.media); return this.media; }

  /** The page has loaded: it gets a line to Mint, and Mint's look. Nobody else can have this line. */
  async meet(window_: Window) {
    this.hangUp();
    const { port1, port2 } = new MessageChannel(), look = await currentLook(), { shown } = this.store.get();
    this.port = port1;
    port1.onmessage = ({ data }: MessageEvent<Record<string, unknown> | null>) => void this.hear(data);
    window_.postMessage({ mint: APP_PAGE }, "*", [port2]);
    const here = shown?.key === this.key, hello: AppHello & { look: AppLook; box: unknown } = { version: APP_PAGE, place: here ? shown.place : null, inside: this.store.inside ? "app" : "browser", media: this.media, kept: kept(this.feature.id),
      assistant: !!this.store.services?.assistant, library: this.feature.library, look, box: this.store.box };
    port1.postMessage({ tell: "hello", with: hello });
    this.tell("shown", here && this.store.drawing);
    for (const next of this.later.splice(0)) next();
  }
  hangUp() { this.port?.close(); this.port = null; for (const done of this.waiting.values()) done(null); this.waiting.clear(); }
  end() { this.hangUp(); this.later = []; window.clearTimeout(this.renew); window.clearTimeout(this.slow); }
  tell(name: string, what?: unknown) { this.port?.postMessage({ tell: name, with: what }); }
  ask(name: string, what?: unknown): Promise<unknown> {
    return new Promise((resolve) => {
      const go = () => { this.waiting.set(++this.count, resolve); this.port!.postMessage({ n: this.count, ask: name, with: what }); };
      if (this.port) go(); else this.later.push(go);
    });
  }

  private async hear(data: Record<string, unknown> | null) {
    if (!data || typeof data !== "object") return;
    if (typeof data.n === "number" && data.ask === undefined) { this.waiting.get(data.n)?.(data.is); this.waiting.delete(data.n); return; }
    if (typeof data.n === "number") {
      const { n } = data, asked = readAsked(data.ask, data.with), port = this.port;
      try { port?.postMessage({ n, is: await this.answer(asked) }); }
      catch (error) { port?.postMessage({ n, error: { message: error instanceof Error ? error.message : "That didn’t work. Try again.", status: error instanceof FeatureError ? error.status : 0, body: error instanceof AppRefused ? error.body : undefined } }); }
      return;
    }
    const told = readTold(data.tell, data.with);
    if (told) this.told(told);
  }
  /** It may move Mint to another page while it is seen, or shortly after somebody tapped something of it. */
  private get moves() { const { shown } = this.store.get(); return shown?.key === this.key || performance.now() - this.tapped < TAPPED; }

  private told(told: NonNullable<ReturnType<typeof readTold>>) {
    const { services } = this.store, { feature } = this;
    switch (told.tell) {
      case "ready": window.clearTimeout(this.slow); this.store.change(this.key, { ready: true, error: "" }); break;
      // Menus of Mint's close with a click anywhere, also in here.
      case "touched": document.body.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true })); break;
      case "cover": this.store.change(this.key, { covering: told.on }); break;
      case "go": if (this.moves && feature.pages.some(({ id, app }) => app && id === told.place.page)) navigate(appPath(feature.id, told.place), told.replace); break;
      case "open": if (this.moves) services?.open(told.open); break;
      case "menu": if (feature.library) services?.menu(told.song, told.x, told.y); break;
      case "wash": this.store.washed(this.key, told.wash); break;
      case "playing": this.store.sounds(this, told.now); break;
      case "play": if (this.moves) services?.play(told.play); break;
      case "save": services?.save(callAddress(feature.id, told.path), told.path, told.name); break;
      case "keep": keep(feature.id, told.name, told.value); break;
      case "assistant": if (this.moves) services?.assistant?.(told.text); break;
      case "add": if (feature.library) services?.add(told.title, told.songs); break;
      case "changed": window.dispatchEvent(new Event("mint:music-changed")); break;
      case "key": document.body.dispatchEvent(new KeyboardEvent("keydown", { ...told.key, bubbles: true, cancelable: true })); break;
    }
  }

  private async answer(asked: Asked | null): Promise<unknown> {
    if (!asked) throw new FeatureError("Mint doesn’t know that question.", 400);
    const { services } = this.store;
    if (["songs", "playlists", "words", "liked", "like"].includes(asked.ask) && !this.feature.library) throw new FeatureError("This plugin may not see the library.", 403);
    switch (asked.ask) {
      case "call": return call(callAddress(this.feature.id, asked.path), asked.method, asked.body);
      case "media": return this.again();
      case "copy": return copyText(asked.text);
      case "toast": return asked.button ? new Promise<boolean>((resolve) => services?.toast(asked.text, asked.tone, { label: asked.button!, onAction: () => { this.tapped = performance.now(); resolve(true); } })) : (services?.toast(asked.text, asked.tone), false);
      case "confirm": return services?.confirm(asked) ?? false;
      case "picture": {
        if (!asked.song && !pictures.has(asked.name!)) return null;
        const src = asked.song ? artworkUrl(asked.song) : asked.name!, drawn = asked.plain ? null : await drawnCover(src, wornTheme());
        if (drawn) return drawnBlob(drawn);
        const response = await fetch(pictureUrl(src), { credentials: "same-origin" });
        return response.ok && response.headers.get("content-type")?.startsWith("image/") ? response.blob() : null;
      }
      case "songs": {
        const params = new URLSearchParams({ kind: "library", start: "0", size: "60", sort: "newest" });
        if (asked.words.trim()) params.set("q", asked.words.trim());
        return (await fetchCatalog(params, AbortSignal.timeout(30_000))).items.map((item): AppSong => ({ id: item.id, title: item.title, artist: item.artist ?? "", album: item.album ?? null, art: !!item.thumb }));
      }
      case "playlists": {
        const list = await musicRequest<CollectionList>("collections"), edit = new Set(editablePlaylists(list).map(({ id }) => id));
        return list.collections.map((one) => {
          const covers = coverUrls(one).slice(0, 4);
          for (const cover of covers) pictures.add(cover);
          return { id: one.id, title: one.title, edit: edit.has(one.id), covers };
        });
      }
      case "words": {
        const response = await fetch(`/api/player/lyrics/${asked.song}`, { credentials: "same-origin" });
        const read = response.ok ? lyricsSchema.safeParse((await response.json() as { lyrics?: unknown }).lyrics) : null, found = lyricLines(read?.success ? read.data : null);
        return found.timed ? found.lines.map(({ time, text }) => ({ time, text })) : [];
      }
      case "liked": { const likes = likesStore(); await likes.load(); return asked.songs.filter((trackId) => likes.isLiked({ trackId })); }
      case "like": return services?.like(asked.song) ?? false;
    }
  }
}

/** A picture that was drawn here; Mint's page may not fetch `data:` addresses. */
const drawnBlob = (url: string) => { const [kind, data] = url.slice(5).split(";base64,"); return new Blob([Uint8Array.from(atob(data!), (sign) => sign.charCodeAt(0))], { type: kind }); };

/** What the plugin's own program refused, with everything it said. */
class AppRefused extends FeatureError { constructor(message: string, status: number, readonly body: Record<string, unknown>) { super(message, status); } }
async function call(path: string, method: string, body?: unknown): Promise<unknown> {
  let response: Response;
  try { response = await fetch(path, { method, credentials: "same-origin", cache: "no-store", redirect: "error", ...(body === undefined ? {} : { headers: { "content-type": "application/json" }, body: JSON.stringify(body) }) }); }
  catch { throw new FeatureError("Mint couldn’t be reached. Try again.", 0); }
  if (response.status === 401) window.dispatchEvent(new Event("mint:session-expired"));
  const answer = response.status === 204 ? null : await response.json().catch(() => null) as Record<string, unknown> | null;
  if (!response.ok) throw new AppRefused(typeof answer?.error === "string" ? answer.error : "That didn’t work. Try again.", response.status, answer ?? {});
  return answer;
}

/** All pages with code of a plugin's own, and the one sound they can have on. */
class Apps {
  services: Services | null = null;
  /** Inside the phone app, which shows this page as its own. */
  inside = false;
  drawing = true;
  box: { top: number; left: number; width: number; height: number } | null = null;
  private view: AppsView = { frames: [], shown: null, playing: null, wash: {} };
  private frames = new Map<string, Frame>();
  private listeners = new Set<() => void>();
  private moved = new Set<() => void>();
  private watching: MutationObserver | null = null;

  constructor() { onFeatures(() => this.weed()); }
  get = () => this.view;
  subscribe = (listener: () => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  private emit(change: Partial<AppsView>) { this.view = { ...this.view, ...change }; for (const listener of this.listeners) listener(); }
  change(key: string, change: Partial<AppFrameView>) { this.emit({ frames: this.view.frames.map((frame) => frame.key === key ? { ...frame, ...change } : frame) }); }
  washed(key: string, wash: AppsView["wash"][string]) { this.emit({ wash: { ...this.view.wash, [key]: wash } }); }

  private drop(key: string) {
    this.frames.get(key)?.end(); this.frames.delete(key);
    const { [key]: _, ...wash } = this.view.wash;
    this.emit({ frames: this.view.frames.filter((frame) => frame.key !== key), playing: this.view.playing?.key === key ? null : this.view.playing, wash });
  }
  /** A plugin that was removed, switched off or changed leaves nothing behind. Its pages for administrators stay while only their own is off. */
  private weed() { const all = currentFeatures(); for (const [key, frame] of this.frames) if (!all.some(({ id, on, pages }) => id === frame.feature.id && pages.some((page) => page.app && (on || page.admin)))) this.drop(key); }
  /** Somebody else signs in. */
  clear() { for (const key of [...this.frames.keys()]) this.drop(key); this.emit({ shown: null }); pictures.clear(); this.watching?.disconnect(); this.watching = null; }

  /** The frame of a page, started if it isn't there yet. A plugin with several such pages has a frame for each. */
  private frame(feature: Feature, page: string): Frame {
    const key = `${feature.id}/${feature.pages.filter(({ app }) => app).length > 1 ? page : ""}`, known = this.frames.get(key);
    if (known && !(known.stale && this.view.playing?.key !== key)) return known;
    if (known) this.drop(key);
    const frame = new Frame(this, feature, page, key);
    this.frames.set(key, frame);
    this.emit({ frames: [...this.view.frames, { key, feature: feature.id, src: "", ready: false, covering: false, error: "" }] });
    this.watch();
    void frame.load(this.inside);
    return frame;
  }
  again(key: string) { const frame = this.frames.get(key), place = this.view.shown?.place; if (!frame) return; this.drop(key); if (place) this.show(frame.feature, place); }

  show(feature: Feature, place: AppPlace) {
    const frame = this.frame(feature, place.page), before = this.view.shown;
    if (before && before.key !== frame.key) this.frames.get(before.key)?.tell("shown", false);
    this.emit({ shown: { key: frame.key, feature: feature.id, place } });
    frame.tell("go", place); frame.tell("shown", this.drawing);
  }
  hide() { const { shown } = this.view; if (!shown) return; this.emit({ shown: null }); this.frames.get(shown.key)?.tell("shown", false); }
  /** The phone app shows another page of its own: only the sound goes on. */
  draw(on: boolean) { this.drawing = on; const { shown } = this.view; if (shown) this.frames.get(shown.key)?.tell("shown", on); }

  /** Somebody tapped an entry of a plugin's. Its page takes it from there. */
  async tap(feature: Feature, tap: AppTap) {
    const frame = this.frame(feature, tap.page);
    frame.tapped = performance.now();
    if (!await frame.ask("tap", tap)) navigate(appPath(feature.id, { page: tap.page }));
  }
  async back() { const { shown } = this.view; return shown ? await this.frames.get(shown.key)?.ask("back") === true : false; }
  /** Starts a set of a plugin's for Mint's DJ. Null when there is none within `most` milliseconds; one that comes later stays quiet. */
  async dj(most: number) {
    const feature = djFeature(currentFeatures()), page = feature?.pages.find(({ app }) => app);
    if (!feature || !page) return null;
    const frame = this.frame(feature, page.id);
    frame.tapped = performance.now();
    let late = false;
    const set = frame.ask("dj").then((answer) => { const set = readSet(answer); if (set && late) frame.tell("act", { do: "close" }); return set; });
    return Promise.race([set, new Promise<null>((resolve) => setTimeout(() => { late = true; resolve(null); }, most))]);
  }
  act(act: AppDo) { const { playing } = this.view; if (playing) this.frames.get(playing.key)?.tell("act", act); }
  duck(level: number) { const { playing } = this.view; if (playing) this.frames.get(playing.key)?.tell("duck", level); }
  key(event: KeyboardEvent) {
    const { shown } = this.view, { key, code, shiftKey, repeat } = event;
    if (shown) this.frames.get(shown.key)?.tell("key", { type: event.type, key, code, shiftKey, repeat });
  }

  sounds(frame: Frame, now: AppPlaying | null) {
    const { playing } = this.view;
    if (!now) { if (playing?.key === frame.key) this.emit({ playing: null }); return; }
    if (playing && playing.key !== frame.key) this.act({ do: "close" });
    this.emit({ playing: { key: frame.key, feature: frame.feature.id, now, since: performance.now() } });
    for (const told of this.moved) told();
  }
  /** Calls `told` whenever the sound says where it is. */
  jumped(told: () => void) { this.moved.add(told); return () => { this.moved.delete(told); }; }

  attach(key: string, element: HTMLIFrameElement) { if (element.contentWindow && element.getAttribute("src")) { this.change(key, { ready: false, covering: false }); void this.frames.get(key)?.meet(element.contentWindow); } }
  place(box: Apps["box"]) { if (JSON.stringify(box) === JSON.stringify(this.box)) return; this.box = box; for (const frame of this.frames.values()) frame.tell("box", box); }
  /** Themes reach the frames as they reach Mint: whatever is set on the page or put in its head is told. */
  private watch() {
    if (this.watching || typeof MutationObserver === "undefined") return;
    let waiting = false;
    this.watching = new MutationObserver(() => {
      if (waiting) return;
      waiting = true;
      requestAnimationFrame(() => { waiting = false; void currentLook().then((look) => { for (const frame of this.frames.values()) frame.tell("look", look); }); });
    });
    this.watching.observe(document.documentElement, { attributes: true });
    this.watching.observe(document.head, { childList: true, subtree: true, characterData: true });
  }
}

export const apps = new Apps();
export const useApps = () => useSyncExternalStore(apps.subscribe, apps.get, apps.get);
/** Seconds the sound has gone on since it last said where it is. */
export const sinceThen = (since: number) => (performance.now() - since) / 1000;
