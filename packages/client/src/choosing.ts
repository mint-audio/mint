/** Which source a song is taken from when several have it: the settings, how sources do, and "Why this one?". */
import * as z from "zod";

/** Every way to choose, as both apps show it. */
export const CHOOSING = [
  { id: "balanced", title: "Balanced", detail: "Good quality that also starts quickly. A better copy may follow later." },
  { id: "best", title: "Best quality", detail: "Lossless where a source has it. Songs may take longer to start." },
  { id: "fastest", title: "Fastest", detail: "Whatever plays first" },
  { id: "order", title: "My order", detail: "The first source in your order that has the song" },
] as const;
export type Choosing = (typeof CHOOSING)[number]["id"];

/** The best that is kept on the server's disk. Sizes are for one song of four minutes. */
export const HIGHEST = [
  { id: "compressed", title: "Compressed", detail: "About 4 to 10 MB a song" },
  { id: "cd", title: "CD quality", detail: "Lossless, about 25 MB a song" },
  { id: "any", title: "No limit", detail: "Studio quality too, 80 MB a song and more" },
] as const;
export type Highest = (typeof HIGHEST)[number]["id"];

/** How long Mint may ask around before a song begins, in milliseconds. */
export const LOOKS = [{ ms: 1000, label: "1 second" }, { ms: 2000, label: "2 seconds" }, { ms: 5000, label: "5 seconds" }, { ms: 10_000, label: "10 seconds" }] as const;
export const COMPARE_MOST = 5;

const maybe = <T extends z.ZodType>(schema: T) => schema.nullable().optional().catch(null).transform((value) => value ?? null);
const list = <T extends z.ZodType>(schema: T) => z.array(z.unknown()).catch([]).transform((rows) => rows.flatMap((row) => { const read = schema.safeParse(row); return read.success ? [read.data] : []; }));
const count = z.number().nonnegative().catch(0);
const choosing = z.enum(["balanced", "best", "fastest", "order"]);
const highest = z.enum(["compressed", "cd", "any"]);
const source = z.string().min(1).max(120);

/** What a file is like. What nobody knows is null. */
export const qualitySchema = z.object({
  codec: maybe(z.string().max(20)), lossless: maybe(z.boolean()),
  /** In Hz. */
  sampleRate: maybe(z.number().positive()), bitDepth: maybe(z.number().positive()),
  /** In kbit/s. */
  bitrate: maybe(z.number().positive()), bytes: maybe(z.number().positive()),
});
export type Quality = z.infer<typeof qualitySchema>;

const statsSchema = z.object({
  /** Songs in Mint whose file came from here. */
  songs: count,
  asked: count, had: count, silent: count, tried: count, saved: count, bytes: count,
  /** Until the first bytes, on average, in milliseconds. */
  startMs: maybe(z.number().nonnegative()),
  /** While a song comes in, in bytes a second. */
  speed: maybe(z.number().nonnegative()),
  /** Average kbit/s of the songs, and the share of them that are lossless and that were worse than announced, 0 to 1. */
  bitrate: maybe(z.number().nonnegative()), lossless: maybe(z.number().min(0).max(1)), overstated: maybe(z.number().min(0).max(1)),
});
export type SourceStats = z.infer<typeof statsSchema>;

const sourceSchema = z.object({
  id: source, name: z.string().min(1).max(100),
  /** Whether this server has it itself, and how many volunteers have it ready now. */
  here: z.boolean().catch(true), volunteers: count,
  /** Of the last 30 days. */
  stats: maybe(statsSchema),
});
export type Source = z.infer<typeof sourceSchema>;

/** `GET /api/sources`, and the answer to `PUT`: a member's own choice. */
const mineSchema = z.object({
  /** Null follows the server. */
  mode: maybe(choosing), order: maybe(z.array(source)),
  /** Whether members may choose. If not, the server's choice counts. */
  mayChoose: z.boolean(),
  /** Whether songs may have another version than the one that plays. Missing from a server that can't show versions. */
  versions: z.boolean().catch(false),
  server: z.object({ mode: choosing, highest }),
  /** Those that are on, in the member's order. */
  sources: list(sourceSchema),
});
export type MySources = z.infer<typeof mineSchema>;
/** Null from a server that can't choose yet, which then has no such settings. */
export const mySources = (body: unknown): MySources | null => mineSchema.safeParse(body).data ?? null;
export type MySourcesChange = { mode?: Choosing | null; order?: string[] | null };

/** `GET /api/admin/sources`, and the answer to `PUT`. */
const adminSchema = z.object({
  mode: choosing, membersChoose: z.boolean(), lookMs: z.number().int().min(500).max(10_000), highest,
  /** All of them in the server's order, also those that are off. */
  sources: list(sourceSchema.extend({
    on: z.boolean(),
    /** The launcher on the server's computer has it, or the Plugins page. */
    managed: z.enum(["launcher", "plugins", "settings"]).catch("plugins"),
  })),
  /** When a plugin with better copies is added: tell the administrator, use them by itself, or never. */
  whenAdded: z.enum(["ask", "auto", "never"]).catch("ask"),
});
export type SourceSettings = z.infer<typeof adminSchema>;
export type AdminSource = SourceSettings["sources"][number];
export const sourceSettings = (body: unknown): SourceSettings | null => adminSchema.safeParse(body).data ?? null;
/** Only what is named changes. */
export type SourceSettingsChange = { mode?: Choosing; membersChoose?: boolean; lookMs?: number; highest?: Highest; order?: string[]; on?: Record<string, boolean>; whenAdded?: SourceSettings["whenAdded"] };

/** `GET /api/admin/sources/stats?days=30`. */
const statsPageSchema = z.object({
  days: z.number().int().positive(),
  sources: list(z.object({
    id: source, name: z.string(), total: statsSchema,
    /** The same for each computer; null is this server. */
    computers: list(z.object({ worker: maybe(z.object({ id: z.string(), name: z.string() })), total: statsSchema })),
    /** Oldest first; days without anything are missing. */
    daily: list(z.object({ day: z.iso.date(), tried: count, saved: count, startMs: maybe(z.number().nonnegative()), speed: maybe(z.number().nonnegative()) })),
  })),
});
export type SourceStatsPage = z.infer<typeof statsPageSchema>;
export const sourceStats = (body: unknown): SourceStatsPage | null => statsPageSchema.safeParse(body).data ?? null;

const offerSchema = z.object({
  source, name: z.string().min(1).max(100),
  /** A volunteer's computer has it. Only administrators see whose. */
  volunteer: z.boolean().catch(false), computer: maybe(z.string()),
  /** `silent`: no answer in time. `later`: not now. */
  answer: z.enum(["yes", "no", "later", "silent", "failed"]).catch("silent"),
  quality: maybe(qualitySchema),
  /** How long until the song could have played, as Mint expected it. */
  startMs: maybe(z.number().nonnegative()), taken: z.boolean().catch(false),
});
export type SourceOffer = z.infer<typeof offerSchema>;

/** `GET /api/sources/songs/{trackId}`: "Why this one?". Without `mode` and `reason` for songs from before Mint compared sources,
 * and for the server's own music; 404 for songs the member can't see. */
const choiceSchema = z.object({
  mode: choosing, reason: z.string().min(1).max(1000), chosenAt: z.string(), quality: maybe(qualitySchema), offers: list(offerSchema),
});
export type SongChoice = z.infer<typeof choiceSchema>;
export const songChoice = (body: unknown): SongChoice | null => choiceSchema.safeParse(body).data ?? null;
/** `GET|POST|DELETE /api/admin/sources/compare`. It downloads only the beginning of each song and keeps nothing. */
const compareSchema = z.object({
  state: z.enum(["none", "running", "done", "stopped"]), done: count, total: count,
  songs: list(z.object({
    trackId: z.string(), title: z.string(), artist: z.string(), reason: maybe(z.string()),
    offers: list(offerSchema.extend({ speed: maybe(z.number().nonnegative()) })),
  })),
});
export type SourceCompare = z.infer<typeof compareSchema>;
export const sourceCompare = (body: unknown): SourceCompare | null => compareSchema.safeParse(body).data ?? null;

const codecs: Record<string, string> = { pcm: "WAV", aac: "AAC", mp3: "MP3", flac: "FLAC", alac: "ALAC", opus: "Opus", vorbis: "Vorbis" };
/** "FLAC · 24-bit · 96 kHz" or "MP3 · 320 kbit/s"; null when nothing is known. */
export function qualityLabel(quality: Quality | null): string | null {
  if (!quality) return null;
  const { codec, lossless, sampleRate, bitDepth, bitrate } = quality;
  const parts = [codec && (codecs[codec] ?? codec.toUpperCase()),
    ...(lossless ? [bitDepth && `${bitDepth}-bit`, sampleRate && `${Math.round(sampleRate / 100) / 10} kHz`] : [bitrate && `${Math.round(bitrate)} kbit/s`])].filter(Boolean);
  return parts.length ? parts.join(" · ") : lossless ? "Lossless" : null;
}

/** Puts new sources behind those that somebody ordered, and leaves out what is gone. */
export const inOrder = <T extends { id: string }>(sources: readonly T[], order: readonly string[] | null): T[] => {
  const place = new Map((order ?? []).map((id, index) => [id, index]));
  return [...sources].sort((a, b) => (place.get(a.id) ?? place.size) - (place.get(b.id) ?? place.size));
};

/** The choice that counts for a member: their own where they may have one. */
export const choosingNow = ({ mode, mayChoose, server }: MySources): Choosing => mayChoose && mode || server.mode;
export const choosingTitle = (mode: Choosing) => CHOOSING.find(({ id }) => id === mode)!.title;
/** With a single source there is nothing to choose, and so no settings. */
export const hasChoice = (mine: MySources | null): mine is MySources => !!mine && mine.sources.length > 1;
/** What a member should know about the server's limit. */
export const limitText = (highest: Highest) => highest === "any" ? "" : `This server keeps songs in ${highest === "cd" ? "CD quality" : "compressed quality"} at most.`;
export const SHARED_COPY = "Everybody here shares one copy of a song. If it’s already good, you hear that one.";

/** "0.4 s" or "12 s", which stay on one line. */
export const startLabel = (ms: number) => ms < 95 ? "under 0.1\u00a0s" : ms < 9950 ? `${(ms / 1000).toFixed(1)}\u00a0s` : `${Math.round(ms / 1000)}\u00a0s`;
/** "850 KB/s" or "4.2 MB/s". */
export const speedLabel = (bytes: number) => bytes < 999_500 ? `${Math.round(bytes / 1000)} KB/s` : `${bytes < 9_950_000 ? (bytes / 1e6).toFixed(1) : Math.round(bytes / 1e6)} MB/s`;
/** How many of the songs it tried to send arrived, 0 to 1. */
export const successOf = ({ tried, saved }: Pick<SourceStats, "tried" | "saved">): number | null => tried ? Math.min(1, saved / tried) : null;
/** "97%", and never 100% while something failed. */
export const shareLabel = (share: number) => `${share < 1 ? Math.min(99, Math.round(share * 100)) : 100}%`;
/** "Lossless", "Mostly lossless" or "About 160 kbit/s". */
export const usualQuality = ({ lossless, bitrate }: Pick<SourceStats, "lossless" | "bitrate">): string | null =>
  lossless !== null && lossless >= 0.95 ? "Lossless" : lossless !== null && lossless > 0.5 ? "Mostly lossless" : bitrate ? `About ${Math.round(bitrate)} kbit/s` : null;
/** One line about a source for members, such as "Mostly lossless · Answers in 0.8 s". */
export const sourceLine = ({ here, volunteers, stats }: Pick<Source, "here" | "volunteers" | "stats">): string => {
  const success = stats && stats.tried >= 5 ? successOf(stats) : null;
  return [...(here ? [] : [volunteers ? "From volunteers’ computers" : "No volunteer has it ready now"]), ...(stats ? [
    usualQuality(stats), stats.startMs !== null && `Answers in ${startLabel(stats.startMs)}`, success !== null && success < 0.9 && `${shareLabel(success)} of downloads worked`,
    stats.songs > 0 && `${stats.songs.toLocaleString("en-US")} ${stats.songs === 1 ? "song" : "songs"}`] : [])].filter(Boolean).join(" · ") || "Not used yet";
};

/** What a source said about one song. */
export const offerLabel = ({ answer, quality, startMs }: Pick<SourceOffer, "answer" | "quality" | "startMs">): string =>
  answer === "no" ? "Doesn’t have it" : answer === "later" ? "Couldn’t help right then" : answer === "silent" ? "Didn’t answer in time" : answer === "failed" ? "Had it, but the download failed"
    : [qualityLabel(quality) ?? "Quality unknown", startMs !== null && `ready in ${startLabel(startMs)}`].filter(Boolean).join(" · ");
/** Whose computer it would come from. */
export const offerFrom = ({ volunteer, computer }: Pick<SourceOffer, "volunteer" | "computer">) => computer ?? (volunteer ? "a volunteer’s computer" : null);
