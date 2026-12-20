/** The pages, cards and panels of plugins that are features of Mint, as the server sends them. Both apps draw the same
 * blocks with their own parts. Whatever this Mint doesn't know is left out, so a newer plugin never breaks a page. */
import type { CreatureAct } from "./creature";
import { featureIcon, type FeatureIcon } from "./feature-icons";
import { pluginPicture } from "./picture";
import { pluginAlbumId, pluginArtistId, pluginResults, type PluginRow } from "./plugins";

/** Says what this Mint can draw. */
export const FEATURE_UI = 1;

export type FeatureColors = [string, string];
export type Tone = "plain" | "accent" | "good" | "warn" | "danger";
export type FeatureTrack = { id: string; title: string; artist: string; album: string | null; thumb: string | null; seconds: number | null; explicit: boolean; artistId: string | null; albumId: string | null };
/** A song in the library, or one a plugin has that isn't saved yet. */
export type SongRef = ({ track: FeatureTrack; found?: undefined } | { found: PluginRow; track?: undefined }) & { note?: string };
export type Ask = { title: string; text?: string; yes?: string; danger?: boolean };
export type Act = { act: string; with?: Record<string, unknown>; ask?: Ask };
export type MintPlace = "home" | "search" | "library" | "liked" | "settings";
export type Tap =
  | { do: "page"; page: string; item?: string; /** In an answer: takes the place of the page it was pressed on, which is gone. */ instead?: true } | { do: "open"; open: MintPlace }
  | { do: "album"; id: string } | { do: "artist"; id: string } | { do: "web"; url: string }
  | { do: "play"; songs: SongRef[]; at: number } | { do: "queue"; songs: SongRef[] }
  | { do: "playlist"; name: string; songs: string[] } | { do: "copy"; text: string }
  | { do: "link"; page: string; item?: string } | { do: "sheet"; sheet: Sheet } | ({ do: "act" } & Act);
export type FeatureButton = { label: string; icon?: FeatureIcon; tone: "main" | "plain" | "danger"; tap: Tap };
export type FeatureCardInfo = { title: string; text?: string; kicker?: string; picture?: string; icon?: FeatureIcon; colors?: FeatureColors; round?: boolean; badge?: string; tap?: Tap; play?: SongRef[] };
export type FeatureRowInfo = { title: string; text?: string; icon?: FeatureIcon; picture?: string; value?: string; badge?: string; tone: Tone; tap?: Tap; switch?: { on: boolean } & Act; menu?: FeatureButton[] };
type FieldStart = { id: string; label: string; help?: string; needed?: boolean };
export type Field = FieldStart & (
  | { kind: "switch"; value: boolean } | { kind: "choice"; options: { value: string; label: string }[]; value?: string }
  | { kind: "text"; max: number; long?: boolean; placeholder?: string; value: string }
  | { kind: "number" | "slider"; min: number; max: number; step: number; value?: number }
  | { kind: "time"; value?: string } | { kind: "secret"; saved?: boolean });
/** A small creature made of letters. It shows its frames in turn. */
export type Companion = { name: string; about?: string; color?: string; frames: string[]; /** While music plays. */ dance?: string[]; /** For a moment after it was tapped. */ happy?: string[]; /** While somebody drags it. */ held?: string[]; /** Milliseconds for each frame. */ pace: number; /** The same while it dances: the beat of the song. */ beat?: number; /** What it does by itself now and then. */ acts?: CreatureAct[];
  say?: { id: string; text: string; button?: FeatureButton }; tap?: Tap; buttons: FeatureButton[] };
export type Block =
  | { kind: "companion"; companion: Companion }
  | { kind: "hero"; kicker?: string; title: string; text?: string; picture?: string; round?: boolean; buttons: FeatureButton[] }
  | { kind: "heading"; title: string; text?: string; button?: FeatureButton }
  | { kind: "text"; text: string }
  | { kind: "notice"; tone: Tone; title?: string; text: string; icon?: FeatureIcon; button?: FeatureButton }
  | { kind: "scene"; picture: string; ratio: number; alt: string; spots: { x: number; y: number; w: number; h: number; label: string; tap: Tap }[] }
  | { kind: "cards"; as: "shelf" | "grid" | "feature"; title?: string; text?: string; cards: FeatureCardInfo[] }
  | { kind: "rows"; title?: string; rows: FeatureRowInfo[] }
  | { kind: "songs"; title?: string; numbered?: boolean; songs: SongRef[] }
  | { kind: "stats"; stats: { value: string; label: string; icon?: FeatureIcon; tone: Tone }[] }
  | { kind: "progress"; label: string; text?: string; tone: Tone; value: number; live?: { from: number; to: number } }
  | { kind: "bars"; title?: string; text?: string; bars: { label: string; value: number; text: string }[] }
  | { kind: "tabs"; tabs: { name: string; page: string; item?: string }[] }
  | { kind: "buttons"; buttons: FeatureButton[] }
  | ({ kind: "form"; fields: Field[]; button: string } & Act)
  | { kind: "empty"; icon: FeatureIcon; title: string; text?: string; button?: FeatureButton };
export type Sheet = { title: string; blocks: Block[] };
export type Screen = { title: string; colors?: FeatureColors; tint?: string; blocks: Block[]; more: FeatureButton[]; /** Seconds. */ refresh?: number;
  /** It says something, and this Mint can draw none of it. */ newer?: true };
export type Reply = { say?: string; screen?: Screen; refresh?: boolean; close?: boolean; do: Tap[] };
export type FeaturePanel = { blocks: Block[]; colors?: FeatureColors };

type Raw = Record<string, unknown>;
export const raw = (value: unknown): Raw => value && typeof value === "object" && !Array.isArray(value) ? value as Raw : {};
export const text = (value: unknown, most = 4000): string | undefined => typeof value === "string" && value.trim() ? value.trim().slice(0, most) : undefined;
const number = (value: unknown): number | undefined => typeof value === "number" && Number.isFinite(value) ? value : undefined;
const within = (value: unknown, low: number, high: number) => { const known = number(value); return known === undefined ? undefined : Math.min(high, Math.max(low, known)); };
export const some = <T>(value: unknown, read: (item: unknown) => T | undefined, most: number): T[] =>
  (Array.isArray(value) ? value : []).slice(0, most).flatMap((item) => { const known = read(item); return known === undefined ? [] : [known]; });
/** Without the parts that aren't there. */
export const tidy = <const T extends object>(value: T): T => Object.fromEntries(Object.entries(value).filter(([, part]) => part !== undefined)) as T;
export const uuid = (value: unknown) => typeof value === "string" && /^[\da-f]{8}(-[\da-f]{4}){3}-[\da-f]{12}$/i.test(value) ? value : undefined;
/** The id of a page, an action or a field. */
export const word = (value: unknown) => typeof value === "string" && /^[a-z0-9_-]{1,40}$/.test(value) ? value : undefined;
export const itemId = (value: unknown) => typeof value === "string" && /^[A-Za-z0-9_-]{1,100}$/.test(value) ? value : undefined;
const actId = (value: unknown) => typeof value === "string" && /^[A-Za-z0-9_.-]{1,80}$/.test(value) ? value : undefined;
export const picture = (value: unknown) => typeof value === "string" && pluginPicture(value) ? value : undefined;
/** Covers of songs come from Mint's own addresses as well. */
const cover = (value: unknown) => typeof value === "string" && value.length <= 2048 && (/^\/api\/[^\s\\]+$/.test(value) || /^https:\/\/[^\s/]+\//.test(value)) ? value : null;
export function colors(value: unknown): FeatureColors | undefined {
  const [first, second] = Array.isArray(value) ? value : [], hex = /^#[\da-f]{6}$/i;
  return hex.test(String(first)) && hex.test(String(second)) ? [String(first), String(second)] : undefined;
}
const tone = (value: unknown): Tone => ["accent", "good", "warn", "danger"].includes(value as string) ? value as Tone : "plain";
export const ids = { album: /^(?:(?:MPRE|OLAK)[A-Za-z0-9_-]{1,100}|al_[A-Za-z0-9_-]{1,2000}|[\da-f-]{36})$/i, artist: /^(?:(?:MPLA)?UC[A-Za-z0-9_-]{1,100}|ar_[A-Za-z0-9_-]{1,2000}|[\da-f-]{36})$/i };

function song(value: unknown): SongRef | undefined {
  const { track, found, note: said } = raw(value), known = raw(track), id = uuid(known.id), title = text(known.title, 1000), note = text(said, 200);
  if (id && title) return tidy({ note, track: {
    id, title, artist: text(known.artist, 1000) ?? "", album: text(known.album, 1000) ?? null, thumb: cover(known.thumb), seconds: number(known.seconds) ?? null, explicit: known.explicit === true,
    artistId: text(known.artistId, 120) ?? null, albumId: text(known.albumId, 120) ?? null } });
  const row = found ? pluginResults({ results: [found] }).results[0] : undefined;
  return row?.kind === "song" ? tidy({ note, found: row }) : undefined;
}
const songs = (value: unknown) => some(value, song, 200);

function act(value: Raw): Act | undefined {
  const name = actId(value.act), ask = raw(value.ask), title = text(ask.title, 200);
  if (!name) return undefined;
  const more = value.with && typeof value.with === "object" && !Array.isArray(value.with) ? value.with as Raw : undefined;
  return tidy({ act: name, with: more, ask: title ? tidy({ title, text: text(ask.text, 1000), yes: text(ask.yes, 60), danger: ask.danger === true || undefined }) : undefined });
}

/** What pressing something does; undefined for anything this Mint doesn't know. `inside` a sheet there is no second one. */
export function readTap(value: unknown, inside = false): Tap | undefined {
  const tap = raw(value);
  const page = word(tap.page), item = itemId(tap.item);
  if (page) return tidy({ do: "page", page, item, instead: tap.instead === true || undefined });
  if (["home", "search", "library", "liked", "settings"].includes(tap.open as string)) return { do: "open", open: tap.open as MintPlace };
  if (typeof tap.album === "string" && (ids.album.test(tap.album) || pluginAlbumId.test(tap.album))) return { do: "album", id: tap.album };
  if (typeof tap.artist === "string" && (ids.artist.test(tap.artist) || pluginArtistId.test(tap.artist))) return { do: "artist", id: tap.artist };
  if (typeof tap.web === "string" && /^https:\/\/[^\s/@\\]+(?:[/?#]\S*)?$/i.test(tap.web) && tap.web.length <= 1200) return { do: "web", url: tap.web };
  if (tap.play) { const list = songs(tap.play); return list.length ? { do: "play", songs: list, at: Math.floor(within(tap.at, 0, list.length - 1) ?? 0) } : undefined; }
  if (tap.queue) { const list = songs(tap.queue); return list.length ? { do: "queue", songs: list } : undefined; }
  if (tap.playlist) {
    const { name, songs: listed } = raw(tap.playlist), title = text(name, 200), list = some(listed, uuid, 500);
    return title && list.length ? { do: "playlist", name: title, songs: list } : undefined;
  }
  const copied = text(tap.copy);
  if (copied) return { do: "copy", text: copied };
  const link = word(tap.link);
  if (link) return tidy({ do: "link", page: link, item });
  if (tap.sheet) { const sheet = inside ? undefined : readSheet(tap.sheet); return sheet && { do: "sheet", sheet }; }
  const asked = act(tap);
  return asked && { do: "act", ...asked };
}

function button(value: unknown, inside: boolean): FeatureButton | undefined {
  const { label, icon, tone: look, tap: does } = raw(value), name = text(label, 80), tap = readTap(does, inside);
  return name && tap ? tidy({ label: name, icon: featureIcon(icon), tone: look === "main" || look === "danger" ? look : "plain", tap }) : undefined;
}

/** A card of a page or of Home. */
export function readCard(value: unknown, inside = false): FeatureCardInfo | undefined {
  const card = raw(value), title = text(card.title, 200), play = songs(card.play);
  return title ? tidy({ title, text: text(card.text, 300), kicker: text(card.kicker, 80), picture: picture(card.picture), icon: featureIcon(card.icon), colors: colors(card.colors),
    round: card.round === true || undefined, badge: text(card.badge, 30), tap: readTap(card.tap, inside), play: play.length ? play : undefined }) : undefined;
}

function row(value: unknown, inside: boolean): FeatureRowInfo | undefined {
  const known = raw(value), title = text(known.title, 200), flip = raw(known.switch), does = act(flip), menu = some(known.menu, (item) => button(item, inside), 6);
  return title ? tidy({ title, text: text(known.text, 500), icon: featureIcon(known.icon), picture: picture(known.picture), value: text(known.value, 80), badge: text(known.badge, 30), tone: tone(known.tone),
    tap: readTap(known.tap, inside), switch: does && typeof flip.on === "boolean" ? { on: flip.on, ...does } : undefined, menu: menu.length ? menu : undefined }) : undefined;
}

const drawings = (value: unknown, most = 8) => { const known = some(value, (frame) => typeof frame === "string" && frame.trim() ? frame.slice(0, 200) : undefined, most); return known.length ? known : undefined; };
export function readCompanion(value: unknown, inside = false): Companion | undefined {
  const pet = raw(value), name = text(pet.name, 40), frames = drawings(pet.frames), say = raw(pet.say), said = text(say.text, 140);
  const acts = some(pet.acts, (item) => { const act = raw(item), shown = drawings(act.frames, 16); return shown && tidy({ frames: shown, pace: within(act.pace, 120, 5000), step: within(act.step, 0, 3) }); }, 12);
  return name && frames ? tidy({ name, about: text(pet.about, 200), color: typeof pet.color === "string" && /^#[\da-f]{6}$/i.test(pet.color) ? pet.color : undefined, frames, dance: drawings(pet.dance), happy: drawings(pet.happy), held: drawings(pet.held),
    beat: within(pet.beat, 200, 2000), acts: acts.length ? acts : undefined,
    pace: within(pet.pace, 250, 5000) ?? 600, say: said && typeof say.id === "string" ? tidy({ id: say.id, text: said, button: button(say.button, inside) }) : undefined, tap: readTap(pet.tap, inside), buttons: some(pet.buttons, (item) => button(item, inside), 2) }) : undefined;
}

/** A field of a form or of a plugin's settings. */
export function readField(value: unknown): Field | undefined {
  const field = raw(value), id = word(field.id), label = text(field.label, 120);
  if (!id || !label) return undefined;
  const start: FieldStart = tidy({ id, label, help: text(field.help, 500), needed: field.needed === true || undefined });
  switch (field.kind) {
    case "switch": return { ...start, kind: "switch", value: field.value === true };
    case "choice": {
      const options = some(field.options, (option) => { const { value: chosen, label: name } = raw(option), shown = text(name, 120); return typeof chosen === "string" && shown ? { value: chosen, label: shown } : undefined; }, 12);
      return options.length > 1 ? tidy({ ...start, kind: "choice", options, value: options.some((option) => option.value === field.value) ? field.value as string : undefined }) : undefined;
    }
    case "text": return tidy({ ...start, kind: "text", max: within(field.max, 1, 2000) ?? 200, long: field.long === true || undefined, placeholder: text(field.placeholder, 200), value: typeof field.value === "string" ? field.value.slice(0, 2000) : "" });
    case "number": case "slider": {
      const min = number(field.min), max = number(field.max), step = number(field.step);
      return min !== undefined && max !== undefined && max > min ? tidy({ ...start, kind: field.kind, min, max, step: step && step > 0 ? step : 1, value: within(field.value, min, max) }) : undefined;
    }
    case "time": return tidy({ ...start, kind: "time", value: typeof field.value === "string" && /^([01]\d|2[0-3]):[0-5]\d$/.test(field.value) ? field.value : undefined });
    case "secret": return tidy({ ...start, kind: "secret", saved: field.saved === true || undefined });
    default: return undefined;
  }
}
export const readFields = (value: unknown, most = 20) => some(value, readField, most);

/** One block; one of a kind this Mint doesn't know becomes its `alt`, if it has one. */
function block(value: unknown, inside: boolean): Block | undefined {
  const b = raw(value), title = text(b.title, 200), said = text(b.text), alt = text(b.alt);
  const buttons = (most: number) => some(b.buttons, (item) => button(item, inside), most), one = () => button(b.button, inside);
  const known = ((): Block | undefined => {
    switch (b.kind) {
      case "hero": return title ? tidy({ kind: "hero", kicker: text(b.kicker, 80), title, text: said, picture: picture(b.picture), round: b.round === true || undefined, buttons: buttons(3) }) : undefined;
      case "heading": return title ? tidy({ kind: "heading", title, text: said, button: one() }) : undefined;
      case "companion": { const companion = readCompanion(b.companion, inside); return companion && { kind: "companion", companion }; }
      case "text": return said ? { kind: "text", text: said } : undefined;
      case "notice": return said ? tidy({ kind: "notice", tone: tone(b.tone), title, text: said, icon: featureIcon(b.icon), button: one() }) : undefined;
      case "scene": {
        const shown = picture(b.picture), ratio = within(b.ratio, 0.5, 3);
        const spots = some(b.spots, (item) => {
          const spot = raw(item), label = text(spot.label, 200), tap = readTap(spot.tap, inside), [x, y, w, h] = [spot.x, spot.y, spot.w, spot.h].map((at) => within(at, 0, 1));
          return label && tap && x !== undefined && y !== undefined && w && h ? { x, y, w: Math.min(w, 1 - x), h: Math.min(h, 1 - y), label, tap } : undefined;
        }, 24);
        return shown && ratio ? { kind: "scene", picture: shown, ratio, alt: alt ?? "", spots } : undefined;
      }
      case "cards": {
        const cards = some(b.cards, (item) => readCard(item, inside), 60);
        return cards.length ? tidy({ kind: "cards", as: b.as === "grid" || b.as === "feature" ? b.as : "shelf", title, text: said, cards }) : undefined;
      }
      case "rows": { const rows = some(b.rows, (item) => row(item, inside), 100); return rows.length ? tidy({ kind: "rows", title, rows }) : undefined; }
      case "songs": { const list = songs(b.songs); return list.length ? tidy({ kind: "songs", title, numbered: b.numbered === true || undefined, songs: list }) : undefined; }
      case "stats": {
        const stats = some(b.stats, (item) => { const stat = raw(item), value = text(stat.value, 40), label = text(stat.label, 60); return value && label ? tidy({ value, label, icon: featureIcon(stat.icon), tone: tone(stat.tone) }) : undefined; }, 6);
        return stats.length ? { kind: "stats", stats } : undefined;
      }
      case "progress": {
        const label = text(b.label, 200), live = raw(b.live), from = within(live.from, 0, 1), to = within(live.to, 0, 1), value = within(b.value, 0, 1);
        const moves = from !== undefined && to !== undefined ? { from, to } : undefined;
        return label && (moves || value !== undefined) ? tidy({ kind: "progress", label, text: said, tone: tone(b.tone), value: value ?? from!, live: moves }) : undefined;
      }
      case "bars": {
        const bars = some(b.bars, (item) => { const bar = raw(item), label = text(bar.label, 40), value = number(bar.value); return label && value !== undefined ? { label, value: Math.max(0, value), text: text(bar.text, 60) ?? String(value) } : undefined; }, 31);
        return bars.length ? tidy({ kind: "bars", title, text: said, bars }) : undefined;
      }
      case "tabs": {
        const tabs = inside ? [] : some(b.tabs, (item) => { const tab = raw(item), name = text(tab.name, 40), page = word(tab.page); return name && page ? tidy({ name, page, item: itemId(tab.item) }) : undefined; }, 5);
        return tabs.length > 1 ? { kind: "tabs", tabs } : undefined;
      }
      case "buttons": { const list = buttons(4); return list.length ? { kind: "buttons", buttons: list } : undefined; }
      case "form": {
        const fields = readFields(b.fields, 12), label = text(b.button, 80), does = act(b);
        return fields.length && label && does ? { kind: "form", fields, button: label, ...does } : undefined;
      }
      case "empty": return title ? tidy({ kind: "empty", icon: featureIcon(b.icon) ?? "puzzle", title, text: said, button: one() }) : undefined;
      default: return undefined;
    }
  })();
  return known ?? (alt ? { kind: "text", text: alt } : undefined);
}
export const readBlocks = (value: unknown, inside = false) => some(value, (item) => block(item, inside), 60);

function readSheet(value: unknown): Sheet | undefined {
  const { title, blocks } = raw(value), name = text(title, 200), inner = readBlocks(blocks, true);
  return name && inner.length ? { title: name, blocks: inner } : undefined;
}

/** A page; null when the answer is nothing like one. */
export function readScreen(value: unknown): Screen | null {
  const screen = raw(value), title = text(screen.title, 200);
  if (!title || !Array.isArray(screen.blocks)) return null;
  const blocks = readBlocks(screen.blocks), refresh = number(screen.refresh);
  return tidy({ title, colors: colors(screen.colors), tint: picture(screen.tint), blocks, more: some(screen.more, (item) => button(item, false), 6),
    refresh: refresh === undefined ? undefined : Math.max(30, refresh), newer: screen.blocks.length > 0 && !blocks.length || undefined });
}

/** What the plugin says after a button. Nothing readable is an answer without words. */
export function readReply(value: unknown): Reply {
  const reply = raw(value);
  return tidy({ say: text(reply.say, 300), screen: readScreen(reply.screen) ?? undefined, refresh: reply.refresh === true || undefined, close: reply.close === true || undefined,
    do: some(reply.do, (item) => readTap(item), 3).filter((tap) => !["act", "album", "artist", "web"].includes(tap.do)) });
}

export function readPanel(value: unknown): FeaturePanel {
  const panel = raw(value);
  return tidy({ blocks: readBlocks(panel.blocks, false), colors: colors(panel.colors) });
}

/** The uuids of saved songs, for a playlist. */
export const savedIds = (list: readonly SongRef[]) => list.flatMap(({ track }) => track ? [track.id] : []);
/** How full a `live` bar is while its song plays. */
export function liveValue({ value, live }: { value: number; live?: { from: number; to: number } }, position = 0, duration = 0) {
  if (!live) return value;
  return live.from + (live.to - live.from) * (duration > 0 ? Math.min(1, Math.max(0, position / duration)) : 0);
}
type Heading = Extract<Block, { kind: "heading" }>;
/** The big title of a page without a hero. A page that begins with a heading has its title there, so it isn't said twice. */
export function screenHead({ title, blocks }: Pick<Screen, "title" | "blocks">): Omit<Heading, "kind"> & { blocks: Block[] } {
  const [first, ...rest] = blocks;
  return first?.kind === "heading" ? tidy({ title: first.title, text: first.text, button: first.button, blocks: rest }) : { title, blocks };
}
/** The colour behind a page of a feature: the page's own picture, then its colours, then the feature's. */
export function screenWash(screen: Pick<Screen, "tint" | "colors" | "blocks"> | null | undefined, usual: FeatureColors): { picture?: string; colors: FeatureColors } {
  const hero = screen?.blocks.find((one) => one.kind === "hero"), shown = screen?.tint ?? (hero?.kind === "hero" ? hero.picture : undefined);
  return { ...(shown ? { picture: shown } : {}), colors: screen?.colors ?? usual };
}

export type FieldValue = string | number | boolean;
export type FieldValues = Record<string, FieldValue>;
/** What is sent to be kept. Null empties a field, and takes away a secret. */
export type SavedValues = Record<string, FieldValue | null>;
/** What one button keeps: everything that is written. Switches and choices are kept as soon as they change. */
export const savesAtOnce = ({ kind }: Field) => kind === "switch" || kind === "choice";
export const writtenValues = (fields: readonly Field[], values: FieldValues, cleared: readonly string[]): SavedValues => Object.fromEntries(fields.flatMap((field): [string, FieldValue | null][] =>
  savesAtOnce(field) ? [] : values[field.id] !== undefined ? [[field.id, values[field.id]!]] : cleared.includes(field.id) ? [[field.id, null]] : []));
/** What a form shows before anybody touches it. A secret is never sent to the app, so it starts empty. */
export const fieldStart = (fields: readonly Field[]): FieldValues => Object.fromEntries(fields.flatMap((field): [string, FieldValue][] =>
  field.kind === "secret" ? [] : field.value === undefined ? field.kind === "slider" ? [[field.id, field.min]] : [] : [[field.id, field.value]]));
/** The first field that isn't right, with what to say under it; the server checks again. */
export function fieldTrouble(fields: readonly Field[], values: FieldValues): { field: string; error: string } | null {
  for (const field of fields) {
    const value = values[field.id], none = value === undefined || typeof value === "string" && !value.trim();
    if (none && field.needed && !(field.kind === "secret" && field.saved)) return { field: field.id, error: "Fill this in first." };
    if (none) continue;
    if (field.kind === "number" && (typeof value !== "number" || !Number.isFinite(value) || value < field.min || value > field.max)) return { field: field.id, error: `Choose a number from ${field.min} to ${field.max}.` };
    if (field.kind === "time" && !/^([01]\d|2[0-3]):[0-5]\d$/.test(String(value))) return { field: field.id, error: "Write a time such as 07:30." };
  }
  return null;
}
