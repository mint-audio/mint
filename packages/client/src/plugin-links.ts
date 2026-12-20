/**
 * Plugins mixed: a song, album or artist of a source that has the files (a supplier) can be the same as one of a source
 * that describes music (a describer), and then shows as that one, with its artist, cover, lyrics and radio. Rows say
 * which other sources have a song as `also`; administrators see why something is linked, undo it, or link by hand.
 */
import * as z from "zod";
import { qualityLabel, qualitySchema, type Quality } from "./choosing";

const text = (most: number) => z.string().trim().min(1).max(most);
const maybe = <T extends z.ZodType>(schema: T) => schema.nullable().optional().catch(null).transform((value) => value ?? null);
const list = <T extends z.ZodType>(schema: T) => z.array(z.unknown()).catch([]).transform((rows) => rows.flatMap((row) => { const read = schema.safeParse(row); return read.success ? [read.data] : []; }));
const count = z.number().int().nonnegative().catch(0);
const source = z.object({ source: text(120), name: text(100) });

/** Another source that has the same song or album, and what its file is like. Names come from the plugins. */
export const alsoSchema = source.extend({ quality: maybe(qualitySchema) });
export type Also = z.infer<typeof alsoSchema>;
/** The `also` of a row, page or song; what makes no sense is left out. */
export const alsoOf = (value: unknown): Also[] => (Array.isArray(value) ? value : []).slice(0, 10).flatMap((row) => alsoSchema.safeParse(row).data ?? []);
/** For schemas of rows that may carry `also`. */
export const alsoField = z.array(z.unknown()).catch([]).transform(alsoOf);

const LOSSLESS = new Set(["flac", "alac", "pcm"]);
const lossless = (quality: Quality) => quality.lossless ?? (quality.codec ? LOSSLESS.has(quality.codec) : null);
const hiRes = (quality: Quality) => !!lossless(quality) && ((quality.bitDepth ?? 0) > 16 || (quality.sampleRate ?? 0) > 48_000);

/** How good a file is in a word or two: "Hi-res", "Lossless" or "320 kbit/s". Null when nothing is known. */
export function qualityWord(quality: Quality | null): string | null {
  if (!quality) return null;
  if (hiRes(quality)) return "Hi-res";
  if (lossless(quality)) return "Lossless";
  return quality.bitrate ? `${Math.round(quality.bitrate)} kbit/s` : null;
}
/** "Lossless in CloudBox", or "Also in CloudBox" where nothing is known about the file. */
export const alsoLabel = ({ name, quality }: Pick<Also, "name" | "quality">) => {
  const word = qualityWord(quality);
  return word ? `${word} in ${name}` : `Also in ${name}`;
};
const rank = ({ quality }: Also) => !quality ? 0 : hiRes(quality) ? 3_000_000 : lossless(quality) ? 2_000_000 : quality.bitrate ?? 1;
/** The one to name where there's room for one: the best file, the first of equals. */
export const bestAlso = (also: readonly Also[]): Also | null => also.reduce<Also | null>((best, one) => !best || rank(one) > rank(best) ? one : best, null);

/** Rows of Mint's catalog and of plugins with each song, album or artist once. A plugin's row that another source
 * describes has the catalog's id: it adds its `also` to the catalog's row and is left out. */
export function withoutTwins<T extends { also?: readonly Also[] }>(catalog: readonly T[], plugins: readonly T[], id: (row: T) => string) {
  const known = new Map<string, number>(), mixed = [...catalog];
  catalog.forEach((row, index) => { if (!known.has(id(row))) known.set(id(row), index); });
  const own = plugins.filter((row) => {
    const at = known.get(id(row));
    if (at === undefined) { known.set(id(row), -1); return true; }
    if (at >= 0) {
      const both = [...mixed[at]!.also ?? [], ...row.also ?? []];
      mixed[at] = { ...mixed[at]!, also: both.filter((one, index) => both.findIndex(({ source }) => source === one.source) === index) };
    }
    return false;
  });
  return { catalog: mixed, plugins: own };
}

/** A song in Mint whose file came from a supplier and which another source describes: its artist, album, lyrics and
 * radio come from there. `name` is that source's. */
const describedSchema = z.object({ id: text(200), albumId: maybe(text(200)), artistIds: z.array(z.string().max(200)).catch([]), name: maybe(text(100)) });
export type Described = z.infer<typeof describedSchema>;
export const describedOf = (value: unknown): Described | null => describedSchema.safeParse(value).data ?? null;

/** `GET` has a saved song's details, among them what describes it. */
export const songInfoPath = (id: string) => `/api/player/info/${encodeURIComponent(id)}`;
/** Only songs in Mint have details, and an id that is a UUID. */
export const savedSongId = (id: string | null | undefined) => !!id && /^[\da-f]{8}-[\da-f]{4}-[\da-f]{4}-[\da-f]{4}-[\da-f]{12}$/i.test(id);
/** An artist of the catalog's (`UC` and 22 more) or a plugin's. */
const artistId = /^UC[A-Za-z0-9_-]{22}$|^UCplugin_[A-Za-z0-9_-]{20}$/;
/** The artist of the song that describes a saved song, from its details: its artist page and radio are that artist's.
 * Null for a song that isn't linked. */
export const describedArtistOf = (info: unknown): string | null =>
  describedOf((info as { track?: { described?: unknown } } | null)?.track?.described)?.artistIds.find((id) => artistId.test(id)) ?? null;

/** For a song's details: who describes it and who else has it, one line each. */
export const describedLines = (described: Described | null, also: readonly Also[]): { label: string; text: string }[] => [
  ...(described?.name ? [{ label: "Described by", text: described.name }] : []),
  ...also.map(({ name, quality }) => ({ label: "Also in", text: [name, qualityLabel(quality) ?? qualityWord(quality)].filter(Boolean).join(" · ") })),
];

// ---- What administrators see -------------------------------------------------------------------------------------

export const LINK_STATES = [
  { id: "auto", title: "Linked by Mint" },
  { id: "manual", title: "Linked by hand" },
  { id: "unsure", title: "Not sure" },
  { id: "none", title: "Nothing found" },
] as const;
export type LinkState = (typeof LINK_STATES)[number]["id"];
const linkState = z.enum(["auto", "manual", "unsure", "none"]);
const confidence = z.enum(["sure", "likely", "unsure"]);
export type LinkConfidence = z.infer<typeof confidence>;
const kind = z.enum(["song", "album", "artist"]);
export type LinkKind = z.infer<typeof kind>;

/** One reason for a link, or for doubt, as `acquisition::links::Clue` writes it. */
const clueSchema = z.discriminatedUnion("clue", [
  z.object({ clue: z.literal("isrc") }),
  z.object({ clue: z.literal("title") }),
  z.object({ clue: z.literal("artist"), share: z.number().min(0).max(1) }),
  z.object({ clue: z.literal("length"), off: z.number().int().nonnegative() }),
  z.object({ clue: z.literal("album") }),
  z.object({ clue: z.literal("tracks"), matched: count, of: count, theirs: count }),
  z.object({ clue: z.literal("place"), at: z.number().int().positive() }),
  z.object({ clue: z.literal("songs"), linked: count, of: count }),
  z.object({ clue: z.literal("explicit"), file: maybe(z.boolean()), described: maybe(z.boolean()) }),
  z.object({ clue: z.literal("doubt"), why: text(300) }),
]);
export type LinkClue = z.infer<typeof clueSchema>;

const marked = (explicit: boolean | null) => explicit === null ? "doesn’t say whether it’s explicit" : explicit ? "is marked explicit" : "is marked clean";
/** One line for each reason. `names` are the supplier's and the describer's. */
export function clueText(clue: LinkClue, names: { supplier: string; describer: string }): string {
  switch (clue.clue) {
    case "isrc": return "The same recording number (ISRC)";
    case "title": return "The same title and version";
    case "artist": return clue.share >= 1 ? "The same artist" : "One of the artists is the same";
    case "length": return clue.off === 0 ? "The same length" : `${clue.off} ${clue.off === 1 ? "second" : "seconds"} apart`;
    case "album": return "The same album";
    case "tracks": return `${clue.matched} of ${clue.of} songs in ${names.supplier} are songs of the album in the same order; it has ${clue.theirs}`;
    case "place": return `Song ${clue.at} on both`;
    case "songs": return `${clue.linked} of ${clue.of} linked songs in ${names.supplier} are by this artist`;
    case "explicit": return `${names.supplier}’s copy ${marked(clue.file)}, ${names.describer}’s ${marked(clue.described)}`;
    case "doubt": return clue.why;
  }
}

/** A song, album or artist on one side of a link. */
const sideSchema = z.object({
  /** As the apps know it: open it like any other. */
  id: text(200), title: text(1000), artist: maybe(text(1000)), album: maybe(text(1000)),
  /** Of an album: its first year. Of a song: its length. */
  year: maybe(text(10)), seconds: maybe(z.number().int().positive().max(86_400)),
  /** Already the address to show it from. */
  picture: maybe(text(2048)), explicit: maybe(z.boolean()), quality: maybe(qualitySchema),
});
export type LinkSide = z.infer<typeof sideSchema>;

const linkSchema = z.object({
  id: z.uuid(), kind, state: linkState, confidence: maybe(confidence),
  supplier: source, describer: source,
  /** What the supplier has. */
  item: sideSchema,
  /** What it is linked to; null while nothing is. */
  described: maybe(sideSchema),
  evidence: list(clueSchema),
  /** The file may be the explicit version of a clean song: it never reaches members who hear only clean songs, unless the song has no other. */
  single: z.boolean().catch(false),
  /** How many links of this item an administrator undid; Mint never makes those again by itself. */
  refused: count,
  /** Who linked it by hand. */
  madeBy: maybe(text(200)),
  checkedAt: z.string(),
});
export type PluginLink = z.infer<typeof linkSchema>;
export const pluginLink = (body: unknown): PluginLink | null => linkSchema.safeParse((body as { link?: unknown } | null)?.link).data ?? null;

/** `hidden`: links of sources that are gone or off. They aren't listed, and count again when the source is back. */
const counts = z.object({ auto: count, manual: count, unsure: count, none: count, waiting: count, hidden: count });
export type LinkCounts = z.infer<typeof counts>;

/** `GET /api/admin/plugin-links`: the links, which supplier is described by which source, and how far Mint got. */
const pageSchema = z.object({
  links: list(linkSchema),
  next: maybe(z.string().max(2000)),
  counts,
  pairs: list(z.object({
    supplier: source,
    /** What an administrator chose: a source, "" for nobody, null for the usual one. */
    describedBy: z.string().max(120).nullable().catch(null),
    /** Who describes it now; null for nobody. */
    describer: maybe(source),
    /** Who describes it while nobody chose: Mint's catalog for one whose songs lack artists or covers, or that asks for
     * it; null for nobody. */
    usual: maybe(source),
    counts,
  })),
  /** The sources that can describe music here. */
  describers: list(source),
});
export type PluginLinksPage = z.infer<typeof pageSchema>;
export const pluginLinksPage = (body: unknown): PluginLinksPage | null => pageSchema.safeParse(body).data ?? null;

/** `GET /api/admin/plugin-links/candidates`: what the describer found to link an item to by hand, best first. */
const candidatesSchema = z.object({
  candidates: list(z.object({ described: sideSchema, confidence: maybe(confidence), evidence: list(clueSchema) })),
});
export type LinkCandidates = z.infer<typeof candidatesSchema>;
export const linkCandidates = (body: unknown): LinkCandidates | null => candidatesSchema.safeParse(body).data ?? null;

const query = (given: Record<string, string | undefined>) => {
  const kept = Object.entries(given).filter((entry): entry is [string, string] => !!entry[1]);
  return kept.length ? `?${new URLSearchParams(kept)}` : "";
};
export type LinksFilter = { state?: LinkState; kind?: LinkKind; supplier?: string; q?: string; next?: string };
export const pluginLinksPath = (filter: LinksFilter = {}) => `/api/admin/plugin-links${query(filter)}`;
/** `GET` says why, `DELETE` undoes it for good. */
export const pluginLinkPath = (id: string) => `/api/admin/plugin-links/${encodeURIComponent(id)}`;
/** `item` is the supplier's id as the apps know it; without `q` Mint searches for its own name. */
export const linkCandidatesPath = (item: string, q?: string) => `/api/admin/plugin-links/candidates${query({ item, q })}`;
/** `POST` with this links by hand, or takes a suggestion; the answer is `{ link }`. */
export type LinkByHand = { item: string; described: string };
/** `PUT` with `{ supplier, describedBy }`: which source describes a supplier's music. */
export const LINK_PAIRS_PATH = "/api/admin/plugin-links/pairs";
export type DescribedByChange = { supplier: string; describedBy: string | null };

/** "Linked by Mint · sure". */
export const linkStateText = ({ state, confidence }: Pick<PluginLink, "state" | "confidence">) =>
  [LINK_STATES.find(({ id }) => id === state)!.title, state === "auto" && confidence].filter(Boolean).join(" · ");
