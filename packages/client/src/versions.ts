/**
 * Versions: each plugin that has a song, what its copies have proven to be, and picking one. The same for any plugin: nothing
 * here knows a plugin by name. The server keeps one file per song for everybody; using a version replaces that file, and
 * likes, playlists and history stay with the song.
 *
 * - `GET  /api/sources/songs/{track}/versions`: what Mint knows at once; it asks the plugins meanwhile (`askingDone`).
 * - `POST /api/sources/songs/{track}/versions {source}`: 202 with the pick; 403 when it isn't allowed, 429 over the day's limit.
 * - `GET  /api/sources/albums/versions?kind=&id=`, `POST /api/sources/albums/versions {kind, id, source}`.
 * - `GET|POST|DELETE /api/admin/sources/versions`: the table on the admin portal's Sources page.
 */
import * as z from "zod";

const maybe = <T extends z.ZodType>(schema: T) => schema.nullable().optional().catch(null).transform((value) => value ?? null);
const list = <T extends z.ZodType>(schema: T) => z.array(z.unknown()).catch([]).transform((rows) => rows.flatMap((row) => { const read = schema.safeParse(row); return read.success ? [read.data] : []; }));
const count = z.number().nonnegative().catch(0);
const source = z.string().min(1).max(200);
const name = z.string().min(1).max(100);

/** What a plugin's copies have proven to be, best first. */
export const LEVELS = ["studio", "lossless", "high", "standard", "unknown"] as const;
export type Level = (typeof LEVELS)[number];
const level = z.enum(LEVELS).catch("unknown");
/** The word on a version's pill; nothing for a plugin that hasn't proven anything yet. */
export const levelWord = (given: Level): string | null =>
  given === "studio" ? "Studio" : given === "lossless" ? "Lossless" : given === "high" ? "High" : given === "standard" ? "Standard" : null;

const pickSchema = z.object({
  source, state: z.enum(["waiting", "working", "done", "nothing", "failed"]), why: maybe(z.string().max(1000)),
});
export type VersionPick = z.infer<typeof pickSchema>;

const versionSchema = z.object({
  source, name, level, format: maybe(z.string().max(60)),
  /** Songs whose files from this plugin were inspected and were as good as it said. */
  proven: count,
  /** Expected seconds until its copy is here. */
  wait: maybe(z.number().nonnegative()),
  state: z.enum(["playing", "available", "asking", "getting", "waiting", "distrusted"]).catch("available"),
  canUse: z.boolean().catch(false), best: z.boolean().catch(false), note: maybe(z.string().max(300)),
});
export type Version = z.infer<typeof versionSchema>;

const songSchema = z.object({
  /** The server's own music, which Mint never replaces. */
  own: z.boolean().catch(false),
  /** Its file isn't here yet; there is nothing to choose until it is. */
  saving: z.boolean().catch(false),
  /** `source` is missing for a song from before Mint wrote that down. */
  playing: maybe(z.object({ source: maybe(source), name, level, format: maybe(z.string().max(60)) })),
  versions: list(versionSchema),
  pick: maybe(pickSchema),
  askingDone: z.boolean().catch(true),
});
export type SongVersions = z.infer<typeof songSchema>;
export const songVersions = (body: unknown): SongVersions | null => songSchema.safeParse(body).data ?? null;
export const songVersionsPath = (track: string) => `/api/sources/songs/${encodeURIComponent(track)}/versions`;
export const pickOf = (body: unknown): VersionPick | null => z.object({ pick: pickSchema }).safeParse(body).data?.pick ?? null;

/** Every row the sheet shows: the copy that plays first, also when its plugin is gone or was never written down. A pick that
 * didn't work out is told in its row. */
export const versionRows = ({ playing, versions, pick }: SongVersions): Version[] => {
  const rows = versions.map((row) => pick && pick.source === row.source && row.state === "available" ? { ...row, note: row.note ?? pickLine(pick, row.name) } : row)
    .sort((a, b) => Number(b.state === "playing") - Number(a.state === "playing"));
  return playing && !rows.some(({ state }) => state === "playing")
    ? [{ ...playing, source: playing.source ?? "", proven: 0, wait: null, state: "playing", canUse: false, best: false, note: null }, ...rows] : rows;
};
/** What becomes of a pick whose plugin isn't in the sheet any more. */
export const lostPick = ({ pick, versions }: SongVersions): string | null =>
  !pick || versions.some(({ source }) => source === pick.source) ? null
    : pick.state === "waiting" || pick.state === "working" ? "The version somebody picked is still on its way." : pickLine(pick, "That plugin");
/** The plugin that the footer offers for the whole album: the best one, the one being fetched, or the one just picked that plays now. */
export const forAlbum = (rows: readonly Version[], pick?: VersionPick | null): Version | undefined =>
  rows.find(({ best }) => best) ?? rows.find(({ state }) => state === "getting" || state === "waiting")
    ?? (pick?.state === "done" ? rows.find(({ state, source }) => state === "playing" && source === pick.source) : undefined);
/** Whether to ask again: plugins are still being asked, or a pick is under way. */
export const keepAsking = ({ askingDone, pick, versions }: SongVersions) =>
  !askingDone || pick?.state === "waiting" || pick?.state === "working" || versions.some(({ state }) => state === "getting" || state === "waiting");
/** After how many milliseconds: in no hurry where a pick only waits, such as until nobody is listening, which can take hours. */
const SOON = 2000, SLOW = 15_000;
export const songPace = ({ askingDone, versions }: SongVersions) => askingDone && versions.some(({ state }) => state === "waiting") ? SLOW : SOON;

/** "about 2 min". */
export const waitLabel = (seconds: number) =>
  seconds < 10 ? "a few seconds" : seconds < 45 ? "under a minute" : seconds < 5400 ? `about ${Math.max(1, Math.round(seconds / 60))} min` : `about ${Math.round(seconds / 3600)} h`;
const songs = (given: number) => `${given.toLocaleString("en-US")} ${given === 1 ? "song" : "songs"}`;
/** "FLAC 16-bit · proven on 212 songs · about 2 min". */
export const versionDetail = ({ format, proven, wait, state }: Pick<Version, "format" | "proven" | "wait" | "state">) =>
  state === "asking" || state === "distrusted" ? "" : [format, state !== "playing" && (proven ? `proven on ${songs(proven)}` : "not proven yet"), state === "available" && wait !== null && waitLabel(wait)].filter(Boolean).join(" · ");
/** What a row says under its detail, from the server or in plain words. */
export const versionNote = ({ name, level, state, wait, note }: Pick<Version, "name" | "level" | "state" | "wait" | "note">): string | null => note ?? (
  state === "asking" ? `Asking ${name}…`
    : state === "getting" ? `Getting it…${wait === null ? "" : ` ${waitLabel(wait)}`}`
    : state === "waiting" ? "Waiting until nobody is listening"
    : state === "distrusted" ? `Says ${levelWord(level)?.toLowerCase() ?? "more"}, but its files weren’t. Mint won’t pick it.` : null);
/** A pick that ended without a new copy, in one line. */
export const pickLine = ({ state, why }: VersionPick, name: string): string | null =>
  state === "nothing" ? why ?? `${name}’s file wasn’t as good as it said, so the copy that plays stays.`
    : state === "failed" ? why ?? `Getting ${name}’s copy didn’t work, so the copy that plays stays.` : null;
/** When the server refuses a pick without saying why. */
export const refusedLine = (status: number) => status === 429 ? "You’ve picked as many versions as you can today. Try again tomorrow."
  : status === 403 ? "You can pick only a version at least as good as the one that plays." : "That didn’t work. Try again.";

export const ASKING_ALBUM = "Asking the plugins…";
export const VERSIONS = "Versions";
export const VERSIONS_LINE = "Each plugin that has this song, and what its copies have proven to be.";
export const ALBUM_VERSIONS_LINE = "Each plugin that has songs of this album, and what its copies have proven to be.";
export const NOBODY_PICKS = "When nobody picks, Mint plays the best proven copy.";
export const SAVING_LINE = "This song is still being saved. You can pick a version when it’s here.";
export const OWN_FILE = "Your server’s own file";
export const OWN_FILE_LINE = "Mint never replaces music that is on this server itself.";

export type AlbumRef = { kind: "catalog" | "plugin" | "library"; id: string };
/** Which kind of album an id is. */
export const albumRef = (id: string): AlbumRef => ({ kind: id.startsWith("MPREplugin_") ? "plugin" : /^(MPRE|OLAK)/.test(id) ? "catalog" : "library", id });
export const ALBUM_VERSIONS_PATH = "/api/sources/albums/versions";
export const albumVersionsPath = ({ kind, id }: AlbumRef) => `${ALBUM_VERSIONS_PATH}?kind=${kind}&id=${encodeURIComponent(id)}`;
const albumSchema = z.object({
  versions: list(z.object({
    source, name, level, has: count, of: count, best: z.boolean().catch(false), canUse: z.boolean().catch(false),
    /** Songs that play from it now, those picked from it that are being fetched, and those that wait, with what for. */
    plays: count, getting: count, waiting: count, note: maybe(z.string().max(300)), distrusted: z.boolean().catch(false),
  })),
  songs: count, askingDone: z.boolean().catch(true),
});
export type AlbumVersions = z.infer<typeof albumSchema>;
export type AlbumVersion = AlbumVersions["versions"][number];
export const albumVersions = (body: unknown): AlbumVersions | null => albumSchema.safeParse(body).data ?? null;
/** "Has 10 of 12 songs · plays 3 now". */
export const albumHas = ({ has, of, plays }: Pick<AlbumVersion, "has" | "of" | "plays">) =>
  `${has >= of ? `Has all ${songs(of)}` : `Has ${has} of ${songs(of)}`}${plays > 0 && plays < of ? ` · plays ${plays} now` : ""}`;
/** Whether the whole album plays from it. */
export const albumPlays = ({ plays, of }: Pick<AlbumVersion, "plays" | "of">) => of > 0 && plays >= of;
/** What a plugin's row says under how many songs it has. */
export const albumNote = ({ getting, waiting, note, distrusted }: Pick<AlbumVersion, "getting" | "waiting" | "note" | "distrusted">): string | null =>
  distrusted ? "Says more than its files were. Mint won’t pick it."
    : getting ? `Getting ${songs(getting)}…${waiting ? ` ${waiting.toLocaleString("en-US")} more wait${waiting === 1 ? "s" : ""}.` : ""}`
    : waiting ? note ?? "Waiting until nobody is listening" : null;
/** Whether to ask again, and after how many milliseconds. */
export const keepAskingAlbum = ({ askingDone, versions }: AlbumVersions) => !askingDone || versions.some(({ getting, waiting }) => getting + waiting > 0);
export const albumPace = ({ askingDone, versions }: AlbumVersions) => askingDone && !versions.some(({ getting }) => getting > 0) ? SLOW : SOON;
/** What the toast says after using a plugin for a whole album. */
export const albumAsked = (body: unknown, name: string): string => {
  const { asked, already, none } = z.object({ asked: count, already: count, none: count }).safeParse(body).data ?? { asked: 0, already: 0, none: 0 };
  return asked ? `Getting ${songs(asked)} from ${name}. The copies that play now stay until then.`
    : already ? `These songs are already as good as ${name}’s.` : none ? `${name} doesn’t have these songs.` : "None of these songs are in Mint yet.";
};

/** Asks `load` now and again after `every` ms while `again` says so, until stopped. A failure stops it, except that once
 * something is shown it takes a few in a row: a pick can take minutes, and phones lose their connection. */
export function watch<T>({ load, read, again, show, failed, every = SOON }: {
  load: () => Promise<unknown>; read: (body: unknown) => T | null; again: (value: T) => boolean; show: (value: T) => void; failed?: (error: unknown) => void; every?: number | ((value: T) => number);
}): () => void {
  let stopped = false, shown = false, missed = 0, timer: ReturnType<typeof setTimeout> | undefined;
  const pace = typeof every === "number" ? () => every : every;
  let wait = typeof every === "number" ? every : SOON;
  const round = () => void load().then((body) => {
    if (stopped) return;
    const value = read(body);
    if (!value) throw new Error("This Mint server can’t show versions yet. Update it and try again.");
    shown = true; missed = 0;
    show(value);
    wait = pace(value);
    if (again(value)) timer = setTimeout(round, wait);
  }).catch((error: unknown) => {
    if (stopped) return;
    if (shown && ++missed < 5) timer = setTimeout(round, wait); else failed?.(error);
  });
  round();
  return () => { stopped = true; clearTimeout(timer); };
}

/** `GET /api/admin/sources/versions`. */
export const ADMIN_VERSIONS_PATH = "/api/admin/sources/versions";
const runSchema = z.object({ done: count, of: count, failed: count, nothing: count, paused: z.enum(["storage", "downloads", "turn", "plugin", "listening"]).nullable().optional().catch(null).transform((value) => value ?? null) });
const adminSchema = z.object({
  rows: list(z.object({
    source, name, level, proven: count,
    /** Songs whose copy would be better from here; `estimate` when that is at most this many. */
    better: count, estimate: z.boolean().catch(false), /** Bytes that those copies would take more, at most. */ space: count,
    /** Songs whose file is from here now, and whether no plugin has more. */
    plays: count, most: z.boolean().catch(false), /** Its files were worse than it said. */ distrusted: z.boolean().catch(false), best: z.boolean().catch(false), run: maybe(runSchema),
  })),
  /** Bytes free on the music drive, when known. */ free: z.number().nonnegative().nullable().optional().catch(null).transform((value) => value ?? null),
  whenAdded: z.enum(["ask", "auto", "never"]).catch("ask"),
});
export type AdminVersions = z.infer<typeof adminSchema>;
export type AdminVersion = AdminVersions["rows"][number];
export type Run = z.infer<typeof runSchema>;
export const adminVersions = (body: unknown): AdminVersions | null => adminSchema.safeParse(body).data ?? null;
export type WhenAdded = AdminVersions["whenAdded"];
export const WHEN_ADDED = [
  { id: "ask", title: "Ask me", detail: "Mint puts a notice under Health, and waits for you here." },
  { id: "auto", title: "Use them by itself", detail: "Mint replaces every song it finds a better copy of, also those nobody picked. This can take a lot of storage." },
  { id: "never", title: "Never", detail: "Songs keep the copy they have." },
] as const satisfies readonly { id: WhenAdded; title: string; detail: string }[];
export const MEMBERS_PICK = "Members can still pick a version of any song in its Versions sheet.";
/** Beside the pill; a plugin without one hasn't sent enough good files yet. */
export const provenLine = ({ proven, level, distrusted }: Pick<AdminVersion, "proven" | "level" | "distrusted">) =>
  distrusted ? "Says more than its files were" : proven && level !== "unknown" ? `on ${songs(proven)}` : "Not proven yet";
/** Songs that a plugin may still improve: the server leaves out those already in line, so a run's are added. */
const left = ({ better, run }: Pick<AdminVersion, "better" | "run">) => better + (run ? Math.max(0, run.of - run.done) : 0);
/** "1,240 songs", "up to 1,240 songs" (also while a run finds out), or what the plugin that plays most songs plays now. */
export const betterLine = (row: Pick<AdminVersion, "better" | "estimate" | "most" | "plays" | "run">) =>
  row.most ? `Plays ${songs(row.plays)} now` : left(row) ? `${row.estimate || row.run ? "up to " : ""}${songs(left(row))}` : "None";
const size = (bytes: number) => bytes >= 1e12 ? `${(bytes / 1e12).toFixed(1)} TB` : bytes >= 1e9 ? `${Math.round(bytes / 1e9)} GB` : `${Math.max(1, Math.round(bytes / 1e6))} MB`;
/** What to warn of before better copies replace songs that nobody picked: the storage they could take, and what is free. */
const storageWarning = (space: number, free: number | null) => {
  const takes = space > 0 ? `This could take up to ${size(space)} more storage` : "Better copies are often several times as big";
  return free === null ? `${takes}.` : `${takes}. ${size(free)} ${free < 2e9 && free >= 1e9 ? "is" : "are"} free${space > free * 0.8 ? ", so the music drive could fill up" : ""}.`;
};
/** The question before a plugin is used for every song it may improve. */
export const useAllWarning = ({ name, better }: Pick<AdminVersion, "name" | "better">) => `Replace up to ${songs(better)} with ${name}’s copies?`;
export const useAllDetail = ({ space }: Pick<AdminVersion, "space">, free: number | null) =>
  `${storageWarning(space, free)} It replaces songs nobody picked too. To get only some songs in better quality, pick them in their Versions sheet instead.`;
/** The same before Mint does it by itself. */
export const AUTO_WARNING = "Replace songs by itself?";
export const autoDetail = (versions: AdminVersions | null) =>
  `Mint will replace every song it finds a better copy of, also those nobody picked. ${storageWarning(Math.max(0, ...(versions?.rows ?? []).filter(({ most }) => !most).map(({ space }) => space)), versions?.free ?? null)} Switching it off later doesn’t bring the smaller files back.`;
export const useAllLabel = (better: number) => `Use for all ${better.toLocaleString("en-US")}`;
/** What to tell after pressing it, when there is nothing to see in the table; null when a run goes on. */
export const runAsked = (body: unknown, { source, name }: Pick<AdminVersion, "source" | "name">): string | null =>
  adminVersions(body)?.rows.some((row) => row.source === source && row.run) ? null : `${name} has nothing better for these songs now.`;
/** "214 of 1,240", and why it waits. */
export const runLine = ({ done, of }: Run) => `${done.toLocaleString("en-US")} of ${of.toLocaleString("en-US")}`;
export const runNote = ({ paused, failed, nothing }: Run): string | null =>
  paused === "storage" ? "Paused: the music drive is full." : paused === "downloads" ? "Paused while members wait for downloads."
    : paused === "turn" ? "Its turn comes after the other plugin’s songs." : paused === "plugin" ? "Paused: the plugin doesn’t answer. Mint tries again."
    : paused === "listening" ? "Waiting until nobody is listening."
    : [nothing > 0 && `${songs(nothing)} weren’t really better`, failed > 0 && `${failed.toLocaleString("en-US")} didn’t work`].filter(Boolean).join(" · ") || null;
