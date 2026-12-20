/** Plugins that are whole features of Mint, for both apps: what this server has, where each shows, and what the server
 * tells about them while an app is open. A server without any says nothing, and then nothing is drawn or asked. */
import { featureIcon, type FeatureIcon } from "./feature-icons";
import { colors, FEATURE_UI, ids, itemId, picture, raw, readCard, readFields, some, text, tidy, uuid, word, type FeatureCardInfo, type FeatureColors, type Field, type FieldValues } from "./feature-ui";
import { pluginAlbumId } from "./plugins";
import { isLight, type Theme } from "./theme";

export { uuid };
export type FeaturePage = { id: string; name: string; icon: FeatureIcon; menu: boolean; admin: boolean; /** It is drawn by code of the plugin, in a sealed frame. */ app: boolean; /** It stands with Mint's own places, before Your Library. */ main: boolean };
/** What a menu entry can be on. The last three only with a page that it opens. */
export type ActionOn = "song" | "album" | "artist" | "playlist" | "queue";
export type FeatureAction = { id: string; name: string; icon: FeatureIcon; on: ActionOn[]; /** The page with code of its own that takes it from there. */ opens?: string };
export type Feature = {
  id: string; name: string; icon: FeatureIcon; colors: FeatureColors; /** False when this member turned it off. */ on: boolean;
  pages: FeaturePage[]; home: boolean; panel: { name: string; icon: FeatureIcon } | null; actions: FeatureAction[];
  /** It has something for the page of an artist. */ artist: boolean; /** It keeps a small creature beside the player. */ companion: boolean; /** It has cards for the page of a playlist. */ shelf: boolean; /** Its page has sets for Mint's DJ. */ dj: boolean; /** Its pages may ask about the library. */ library: boolean;
  /** It may send messages. */ notices: boolean; unseen: number;
};
const COLORS: FeatureColors = ["#1f8f5f", "#0b5c63"];

function feature(value: unknown): Feature | undefined {
  const known = raw(value), id = word(known.id), name = text(known.name, 60);
  if (!id || !name) return undefined;
  const icon = featureIcon(known.icon) ?? "puzzle", panel = raw(known.panel), panelName = text(panel.name, 40);
  return {
    id, name, icon, colors: colors(known.colors) ?? COLORS, on: known.on !== false,
    pages: some(known.pages, (item) => { const page = raw(item), at = word(page.id), title = text(page.name, 40); return at && title ? { id: at, name: title, icon: featureIcon(page.icon) ?? icon, menu: page.menu === true, admin: page.admin === true, app: page.app === true, main: page.app === true && page.main === true } : undefined; }, 12),
    home: known.home === true, panel: panelName ? { name: panelName, icon: featureIcon(panel.icon) ?? icon } : null,
    actions: some(known.actions, (item) => {
      const action = raw(item), at = word(action.id), title = text(action.name, 60), opens = word(action.opens);
      const on = some(action.on, (kind) => kind === "song" || kind === "album" || opens && (kind === "artist" || kind === "playlist" || kind === "queue") ? kind : undefined, 5);
      return at && title && on.length ? { id: at, name: title, icon: featureIcon(action.icon) ?? icon, on, ...(opens ? { opens } : {}) } : undefined;
    }, 4),
    artist: known.artist === true, companion: known.companion === true, shelf: known.shelf === true, dj: known.dj === true, library: known.library === true,
    notices: known.notices === true, unseen: typeof known.unseen === "number" && known.unseen > 0 ? Math.floor(known.unseen) : 0,
  };
}
/** The features in the answer of `/api/browser-auth/session`. One that can't be read never hides the others. */
export const featuresOf = (session: unknown): Feature[] => some((session as { features?: unknown } | null)?.features, feature, 50);

/** The button under the lyrics that turns the singer down, as the plugin that brings it calls it. */
export type FeatureVoice = { name: string; icon: FeatureIcon; /** The plugin. */ feature?: string };
const SING: FeatureVoice = { name: "Sing", icon: "singer" };
/** None without such a plugin. A server from before this was a plugin doesn't speak of it, and has it built in. */
export function voiceOf(session: unknown): FeatureVoice | null {
  const said = (session as { voice?: unknown } | null | undefined)?.voice;
  if (said === undefined) return SING;
  const known = raw(said), name = text(known.name, 40);
  return name ? tidy({ name, icon: featureIcon(known.icon) ?? SING.icon, feature: word(known.feature) }) : null;
}

/** The plugin that hosts the music (`player.host`), for both players and where Mint offers it. host.ts does the hosting. */
export type FeatureHost = {
  /** The plugin. */ feature: string; /** What Mint calls it, "DJ". */ name: string; /** Of its card on Home; its screen has the first. */ colors: FeatureColors; /** For Home. */ card: { kicker: string; title: string; text: string } | null;
  /** A page of the plugin's that speaks in a browser, and the one address it needs files from. */ voices: { page: string; from: string } | null; /** The plugin whose ready sets it plays. */ sets?: string;
};
/** None without such a plugin, and none from a server where the DJ is still built in: this app doesn't know that one. */
export function hostOf(session: unknown): FeatureHost | null {
  const known = raw((session as { host?: unknown } | null | undefined)?.host), id = word(known.feature), name = text(known.name, 20);
  if (!id || !name) return null;
  const card = raw(known.card), title = text(card.title, 60), voices = raw(known.voices), page = ownFile(voices.page), from = typeof voices.from === "string" && /^https:\/\/[A-Za-z0-9.-]+\/[A-Za-z0-9._~/-]*\/$/.test(voices.from) && !voices.from.includes("..") ? voices.from : undefined;
  return tidy({ feature: id, name, colors: colors(known.colors) ?? COLORS, card: title ? { kicker: text(card.kicker, 60) ?? name, title, text: text(card.text, 120) ?? "" } : null,
    voices: page && from ? { page, from } : null, sets: word(known.sets) });
}
const ownFile = (value: unknown) => typeof value === "string" && /^[A-Za-z0-9._/-]{1,200}$/.test(value) && !value.includes("..") ? value : undefined;

let features: Feature[] = [], voice: FeatureVoice | null = SING, host: FeatureHost | null = null;
const listeners = new Set<() => void>();
const keep = (next: Feature[], sings = voice, hosts = host) => {
  if (JSON.stringify([next, sings, hosts]) === JSON.stringify([features, voice, host])) return;
  features = next; voice = sings; host = hosts;
  for (const listener of listeners) listener();
};
/** What this server has, as its session last said. */
export const currentFeatures = () => features;
export const currentVoice = () => voice;
export const currentHost = () => host;
/** The session is asked for again and again: nothing redraws unless something changed. */
export const setFeatures = (session: unknown) => keep(featuresOf(session), voiceOf(session), hostOf(session));
export const onFeatures = (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; };
/** The messages were looked at. */
export const featuresSeen = () => keep(features.map((item) => item.unseen ? { ...item, unseen: 0 } : item));

/** Those this member uses. */
export const usedFeatures = (all: readonly Feature[]) => all.filter(({ on }) => on);
export type FeaturePlace = { feature: Feature; page: FeaturePage; /** The feature's name, or the page's when it has several in the menu. */ name: string; icon: FeatureIcon };
/** The entries beside Your Library, one after the other. */
export const featurePlaces = (all: readonly Feature[]): FeaturePlace[] => usedFeatures(all).flatMap((item) => {
  const pages = item.pages.filter(({ menu, admin, main }) => menu && !admin && !main);
  return pages.map((page) => ({ feature: item, page, name: pages.length > 1 ? page.name : item.name, icon: pages.length > 1 ? page.icon : item.icon }));
});
/** The places beside Home and Search, each with the page's own name and sign. */
export const mainPlaces = (all: readonly Feature[]): FeaturePlace[] => usedFeatures(all).flatMap((item) => item.pages.filter(({ main, admin }) => main && !admin).map((page) => ({ feature: item, page, name: page.name, icon: page.icon })));
/** Whether a page is drawn by the plugin's own code. */
export const isAppPage = (item: Feature | undefined, page: string) => !!item?.pages.find(({ id }) => id === page)?.app;
/** The feature whose page has sets for Mint's DJ. */
export const djFeature = (all: readonly Feature[]) => usedFeatures(all).find(({ dj }) => dj);
/** At most `most` entries; the others are behind one more. Where only one fits, several share it. */
export const splitPlaces = (places: readonly FeaturePlace[], most: number) => places.length <= most ? { shown: [...places], more: [] }
  : most === 1 ? { shown: [], more: [...places] } : { shown: places.slice(0, most), more: places.slice(most) };
/** How much room a theme has on a wide screen: most have a list, some one row of places, and Pocket's pad is full, so there it is beside the account. */
export const placeRoom = (theme: Theme) => ({ account: theme.look === "pocket", most: theme.look === "pocket" || theme.layout.nav === "top" || theme.layout.nav === "dock" ? 1 : 3 });
export type FeaturePanelPlace = { id: string; name: string; icon: FeatureIcon; feature: Feature };
/** What stands beside lyrics and the queue. */
export const featurePanels = (all: readonly Feature[]): FeaturePanelPlace[] => usedFeatures(all).flatMap((item) => item.panel ? [{ ...item.panel, id: item.id, feature: item }] : []);
/** Entries of a song's or an album's menu. */
export const featureActions = (all: readonly Feature[], on: ActionOn) => usedFeatures(all).flatMap((item) => item.actions.filter((action) => action.on.includes(on)).map((action) => ({ feature: item, action })));
/** Entries that Mint asks the plugin's program about, and those that a page of the plugin takes from there. */
export const askActions = (all: readonly Feature[], on: ActionOn) => featureActions(all, on).filter(({ action }) => !action.opens);
export const openActions = (all: readonly Feature[], on: ActionOn) => featureActions(all, on).filter(({ action }) => action.opens);
/** Whether a menu can offer them: songs in the library, and albums of the library or a catalog. */
export const canAct = (kind: "song" | "album", id: string | undefined) => kind === "song" ? !!uuid(id) : !!id && (ids.album.test(id) || pluginAlbumId.test(id));
/** The library's songs on a page of a catalog album. */
export const savedOfAlbum = (album: unknown): string[] => some(raw(album).tracks, (item) => uuid(raw(raw(item).library).trackId), 500);
export const NONE_SAVED = "None of these songs are in Mint yet.";
/** Messages not yet seen; undefined when nothing here sends any, so there is no bell. */
export const unseenNotices = (all: readonly Feature[]): number | undefined => {
  const sending = usedFeatures(all).filter(({ notices }) => notices);
  return sending.length ? sending.reduce((sum, { unseen }) => sum + unseen, 0) : undefined;
};
export const featurePageName = (item: Feature | undefined, page: string) => item?.pages.find(({ id }) => id === page)?.name;

const part = encodeURIComponent;
const path = (id: string, rest: string) => `/api/features/${part(id)}/${rest}`;
/** What the plugin may want to know to draw: the theme's look, light or dark, and how wide the app is. */
export const featureLook = (theme: Theme, wide: boolean) => `ui=${FEATURE_UI}&look=${part(theme.look)}&light=${isLight(theme) ? 1 : 0}&wide=${wide ? 1 : 0}`;
export const FEATURE_HOME = "/api/features/home", FEATURE_NOTICES = "/api/features/notices", FEATURE_SEEN = "/api/features/notices/seen";
export const featureHomePath = (look: string) => `${FEATURE_HOME}?${look}`;
export const featureScreenPath = (id: string, page: string, item: string | undefined, look: string) => path(id, `screen/${part(page)}${item ? `/${part(item)}` : ""}?${look}`);
export const featurePanelPath = (id: string, song: string, look: string) => path(id, `panel?song=${part(song)}&${look}`);
/** The part of an artist's page, who is known by name whatever source they come from. */
export const featureArtistPath = (id: string, name: string, look: string) => path(id, `artist?name=${part(name)}&${look}`);
/** With the song that plays, for creatures that listen along. */
export const featureCompanionPath = (id: string, look: string, song?: string) => path(id, `companion?${song && uuid(song) ? `song=${part(song)}&` : ""}${look}`);
export const featureActPath = (id: string, look?: string) => path(id, look ? `act?${look}` : "act");
export const featureSettingsPath = (id: string) => path(id, "settings");
export const featureErasePath = (id: string) => path(id, "erase");
export const featureServerPath = (id: string) => path(id, "server");
/** POST fetches the files, DELETE stops fetching them. */
export const featurePackPath = (id: string, pack: string) => path(id, `packs/${part(pack)}`);
/** What a player asks the one that hosts the music. */
export const featureHostPath = (id: string) => path(id, "host");
/** A call of the plugin's own: `sound` of a line, for one. */
export const featureCallPath = (id: string, call: string) => path(id, `call/${call}`);
/** Where its own pages are, and how their sound is fetched. */
export const featureOpenPath = (id: string) => path(id, "open");
export type FeatureOpen = { pages: Record<string, string>; files: string; media: string; seconds: number };
export function readOpen(id: string, body: unknown): FeatureOpen | null {
  const known = raw(body), { files, media, seconds } = known, start = `/api/features/${part(id)}/`;
  const own = (value: unknown, kind: string): value is string => typeof value === "string" && value.startsWith(start + kind) && /^[A-Za-z0-9/_-]+\/$/.test(value);
  const pages = Object.fromEntries(Object.entries(raw(known.pages)).filter((entry): entry is [string, string] => !!word(entry[0]) && !!ownFile(entry[1])));
  return own(files, "app/") && own(media, "open/") ? { pages, files, media, seconds: typeof seconds === "number" && seconds > 60 ? seconds : 3600 } : null;
}
export const featureShelfPath = (id: string, playlist: string) => path(id, `call/shelf/playlist/${part(playlist)}`);
/** What a feature made of a playlist, for the top of its page. `songs` are the covers in it. */
export type ShelfCard = { id: string; title: string; text: string; /** When it was made. */ at?: number; colors: FeatureColors; songs: string[]; kept: boolean; busy: boolean; page: string; item?: string };
export function readShelf(body: unknown): { title: string; cards: ShelfCard[] } | null {
  const known = raw(body), title = text(known.title, 80);
  const cards = some(known.cards, (item) => {
    const card = raw(item), id = itemId(card.id), name = text(card.title, 200), page = word(card.page);
    return id && name && page ? tidy({ id, title: name, text: text(card.text, 120) ?? "", at: typeof card.at === "number" ? card.at : undefined, colors: colors(card.colors) ?? COLORS, songs: some(card.songs, uuid, 5), kept: card.kept === true, busy: card.busy === true, page, item: itemId(card.item) }) : undefined;
  }, 60);
  return title && cards.length ? { title, cards: cards as ShelfCard[] } : null;
}
export const featureRunPath = (id: string, tick: string) => path(id, `run/${part(tick)}`);

/** Where a button was pressed. */
export type ActFrom = { place: "page" | "panel" | "artist" | "companion" | "home" | "menu"; page?: string; item?: string };
export type ActAbout = { kind: "song" | "album"; id?: string; title?: string; songs?: string[] };
export type ActBody = { act: string; with?: Record<string, unknown>; input?: FieldValues; from: ActFrom; about?: ActAbout; /** One press, however often it is sent. */ press: string };

export type HomeCard = { feature: string; card: FeatureCardInfo };
export const readHomeCards = (body: unknown): HomeCard[] => some(raw(body).cards, (item) => {
  const { feature: id, card } = raw(item), owner = word(id), known = readCard(card);
  return owner && known ? { feature: owner, card: known } : undefined;
}, 20);

export type FeatureNotice = { id: number; feature: string; title: string; text?: string; icon?: FeatureIcon; picture?: string; page?: string; item?: string; seen: boolean; at: string | null };
function notice(value: unknown, owner?: string): FeatureNotice | undefined {
  const known = raw(value), id = known.id, from = word(known.feature) ?? owner, title = text(known.title, 80);
  return typeof id === "number" && from && title ? tidy({ id, feature: from, title, text: text(known.text, 200), icon: featureIcon(known.icon), picture: picture(known.picture), page: word(known.page), item: itemId(known.item),
    seen: known.seen === true, at: typeof known.at === "string" ? known.at : null }) : undefined;
}
export const readNotices = (body: unknown): FeatureNotice[] => some(raw(body).notices, (item) => notice(item), 50);

export type FeatureSettings = { on: boolean; notices: boolean; /** What it learns about the member, in sentences. */ knows: string[]; fields: Field[] };
export function readFeatureSettings(body: unknown): FeatureSettings {
  const known = raw(body);
  return { on: known.on !== false, notices: known.notices !== false, knows: some(known.knows, (item) => text(item, 300), 20), fields: readFields(known.fields) };
}
/** Large files that a way of doing something needs, which Mint fetches when an administrator says so. */
export type FeaturePack = { id: string; name: string; about?: string; /** Its setting says so. */ chosen: boolean; size: string; /** From 0 to 1, while it comes. */ done: number; state: "ready" | "missing" | "fetching" | "failed" | "unfit"; note?: string };
export type FeatureServer = {
  fields: Field[]; /** What it asks for, in sentences. */ asks: string[];
  services: { id: string; name: string; about?: string; state: string; ok: boolean }[];
  schedule: { id: string; name: string; last: string | null; next: string | null; trouble?: string }[];
  /** Events it hasn't taken yet. */ waiting: number; trouble?: string; troubleAt: string | null; pages: FeaturePage[];
  packs: FeaturePack[]; /** Plugins it can't do without that aren't here. */ needs: string[];
};
export function readFeatureServer(body: unknown): FeatureServer {
  const known = raw(body), when = (value: unknown) => typeof value === "string" && !Number.isNaN(Date.parse(value)) ? value : null;
  return {
    fields: readFields(known.fields), asks: some(known.asks, (item) => text(item, 300), 20),
    services: some(known.services, (item) => {
      const service = raw(item), id = text(service.id, 60), name = text(service.name, 60) ?? id;
      const ok = service.ok !== false && !/^(down|failed|stopped|off|error|trouble)$/i.test(String(service.state ?? ""));
      return id && name ? tidy({ id, name, about: text(service.about, 300), state: text(service.text, 300) ?? (ok ? "Running" : "Not running"), ok }) : undefined;
    }, 10),
    schedule: some(known.schedule, (item) => { const tick = raw(item), id = word(tick.id), name = text(tick.name, 80); return id && name ? tidy({ id, name, last: when(tick.last), next: when(tick.next), trouble: text(tick.trouble, 500) }) : undefined; }, 8),
    waiting: typeof known.waiting === "number" ? Math.max(0, Math.floor(known.waiting)) : 0,
    trouble: text(known.trouble, 500), troubleAt: when(known.troubleAt),
    pages: some(known.pages, (item) => { const page = raw(item), id = word(page.id), name = text(page.name, 40); return id && name ? { id, name, icon: featureIcon(page.icon) ?? "puzzle", menu: false, admin: true, app: page.app === true, main: false } : undefined; }, 12),
    packs: some(known.packs, (item) => {
      const pack = raw(item), id = word(pack.id), name = text(pack.name, 60), state = (["ready", "missing", "fetching", "failed", "unfit"] as const).find((one) => one === pack.state);
      const [got, bytes] = [pack.got, pack.bytes].map((count) => typeof count === "number" && count > 0 ? count : 0) as [number, number];
      return id && name && state ? tidy({ id, name, about: text(pack.about, 300), chosen: pack.chosen === true, size: text(pack.size, 20) ?? "", done: bytes ? Math.min(1, got / bytes) : 0, state, note: text(pack.note, 500) }) : undefined;
    }, 8),
    needs: some(known.needs, (item) => text(item, 60), 8),
  };
}

/** What the live connection says about a feature. */
export type FeatureNews = { list: true; /** The connection was away, so anything may have changed. */ missed?: true } | { id: string; changed: string[] } | { id: string; notice: FeatureNotice };
export function readFeatureNews(data: unknown): FeatureNews | null {
  const known = raw(data), id = word(known.id);
  if (known.list === true) return { list: true };
  if (!id) return null;
  const told = notice(known.notice, id);
  if (told) return { id, notice: told };
  const changed = some(known.changed, (item) => typeof item === "string" && item.length <= 160 ? item : undefined, 100);
  return changed.length ? { id, changed } : null;
}
const watching = new Set<(news: FeatureNews) => void>();
/** Passes news on to whatever is open, and counts a message. */
export function tellFeatures(data: unknown): FeatureNews | null {
  const news = readFeatureNews(data);
  if (!news) return null;
  if ("notice" in news) keep(features.map((item) => item.id === news.id ? { ...item, unseen: item.unseen + 1 } : item));
  for (const listener of [...watching]) listener(news);
  return news;
}
let heard: "never" | "now" | "before" = "never";
/** Tell this how the live connection is. What was said while it was away is lost, so all that is open looks again; true then. */
export function featuresLive(live: boolean): boolean {
  const missed = live && heard === "before";
  heard = live ? "now" : heard === "never" ? "never" : "before";
  if (missed) for (const listener of [...watching]) listener({ list: true, missed: true });
  return missed;
}
export const onFeatureNews = (listener: (news: FeatureNews) => void) => { watching.add(listener); return () => { watching.delete(listener); }; };
/** Whether news is about one part: "home", "panel", "artist", "companion", a page, or a page with one item. A page alone means each of its items too. */
export const newsAbout = (news: FeatureNews, id: string, place: string) =>
  "missed" in news || "changed" in news && news.id === id && news.changed.some((changed) => changed === place || place.startsWith(`${changed}/`));

export const featureSilent = (name: string) => `${name} isn’t answering right now.`;
export const FEATURE_GONE = "This isn’t here any more.", FEATURE_NEWER = "Update Mint to see this page.", FEATURE_OFFLINE = "Connect to Mint to do this.", NO_PANEL = "Nothing here for this song.";
