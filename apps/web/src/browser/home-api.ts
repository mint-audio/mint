import * as z from "zod";
import { MIXES, STARTERS_PATH, type Mix } from "@mint/client/home";
import { originSchema, type Origin } from "@mint/client/plugins";
import { alsoField, type Also } from "@mint/client/plugin-links";
import { safeThumbnailUrl, albumIdPattern, artistIdPattern, type SongContext } from "./catalog-api";

export type TileKind = "liked" | "album" | "artist" | "playlist" | "ytAlbum" | "ytArtist";
export type HomeTile = { kind: TileKind; id: string; title: string; subtitle: string | null; imageUrl: string | null; /** Four albums, for a playlist without its own cover. */ artworkUrls?: string[]; href: string };
export type HomeSong = {
  kind: "song"; trackId: string | null; videoId: string | null; title: string; artist: string; album: string | null;
  imageUrl: string | null; artistId: string | null; albumId: string | null; importable: boolean; explicit?: boolean;
  library: { trackId: string; stage: string; progress: number } | null; context: SongContext; origin?: Origin | null;
  /** Other sources that have it. */ also?: Also[];
};
export type HomeShelf =
  | { id: string; title: string; subtitle: string | null; kind: "cards" | "artists"; items: HomeTile[] }
  | { id: string; title: string; subtitle: string | null; kind: "songs"; items: HomeSong[] };
export type HomeData = { quickPicks: HomeTile[]; /** Mixes with enough songs to play. */ mixes: Mix[]; shelves: HomeShelf[] };

const text = z.string().trim().min(1).max(1000);
const optionalText = z.string().max(1000).nullable().optional().catch(null).transform((value) => value?.trim() || null);
const uuid = z.uuid();
const videoIdPattern = /^[A-Za-z0-9_-]{11}$/;
const artworkPath = /^\/api\/artwork\/[A-Za-z0-9_.~%-]+(?:\/[A-Za-z0-9_.~%-]+)*(?:\?[A-Za-z0-9_.~%=&-]*)?$/;

/** Same-origin library artwork or an allowlisted provider thumbnail; anything else renders the quiet placeholder. */
export function safeHomeImage(value: unknown): string | null {
  if (typeof value === "string" && value.length <= 2048 && artworkPath.test(value) && !value.includes("..")) return value;
  return safeThumbnailUrl(value);
}

const ids: Record<TileKind, (id: string) => boolean> = {
  liked: (id) => id.length <= 128,
  album: (id) => /^al_[A-Za-z0-9_-]{1,2000}$/.test(id),
  artist: (id) => /^ar_[A-Za-z0-9_-]{1,2000}$/.test(id),
  playlist: (id) => uuid.safeParse(id).success,
  ytAlbum: (id) => albumIdPattern.test(id),
  ytArtist: (id) => artistIdPattern.test(id),
};

export function tileHref(kind: TileKind, id: string) {
  const encoded = encodeURIComponent(id);
  switch (kind) {
    case "liked": return "/app/collection?tab=likes";
    case "album": return `/app/library/albums/${encoded}?type=track`;
    case "artist": return `/app/library/artists/${encoded}?type=album`;
    case "playlist": return `/app/collection/${encoded}`;
    case "ytAlbum": return `/app/album/${encoded}`;
    case "ytArtist": return `/app/artist/${encoded}`;
  }
}

/** Server links must stay inside the member app; otherwise the destination is derived from the tile. */
function safeHref(value: unknown, kind: TileKind, id: string) {
  return typeof value === "string" && value.length <= 2048 && /^\/app(?:[/?][A-Za-z0-9_.~%=&/?:+-]*)?$/.test(value) &&
    !value.includes("..") && !value.includes("//") ? value : tileHref(kind, id);
}

const tileSchema = z.object({
  kind: z.enum(["liked", "album", "artist", "playlist", "ytAlbum", "ytArtist"]),
  id: z.string().max(2048), title: text, subtitle: optionalText,
  imageUrl: z.unknown().optional().transform(safeHomeImage), href: z.unknown().optional(),
  artworkUrls: z.array(z.unknown()).max(4).optional().catch(undefined).transform((urls) => {
    const safe = urls?.map(safeHomeImage).filter((url) => url !== null);
    return safe?.length === 4 ? safe : undefined;
  }),
}).refine((tile) => ids[tile.kind](tile.id)).transform((tile): HomeTile => ({
  kind: tile.kind, id: tile.id, title: tile.title, subtitle: tile.subtitle, imageUrl: tile.imageUrl, ...(tile.artworkUrls ? { artworkUrls: tile.artworkUrls } : {}),
  href: safeHref(tile.href, tile.kind, tile.id),
}));

const libraryState = z.object({ trackId: uuid, stage: z.string().min(1).max(64), progress: z.number().min(0).max(1) })
  .nullable().optional().catch(null).transform((value) => value ?? null);
const optionalPattern = (pattern: RegExp) => z.unknown().optional()
  .transform((value) => typeof value === "string" && pattern.test(value) ? value : null);
const contextSchema = z.object({ artistId: z.string().optional(), albumId: z.string().optional(), query: z.string().optional() })
  .partial().nullable().optional().catch(null);

function songContext(context: z.infer<typeof contextSchema>, title: string, artist: string): SongContext {
  if (context?.albumId && albumIdPattern.test(context.albumId)) return { albumId: context.albumId };
  if (context?.artistId && artistIdPattern.test(context.artistId)) return { artistId: context.artistId };
  const query = (context?.query?.trim() || [title, artist].filter(Boolean).join(" ")).slice(0, 200);
  return { query: query.replace(/[\u0000-\u001f\u007f]/gu, " ") };
}

const songSchema = z.object({
  kind: z.literal("song"), trackId: optionalPattern(/^[0-9a-f-]{36}$/i).refine((value) => value === null || uuid.safeParse(value).success),
  videoId: optionalPattern(videoIdPattern), title: text, artist: z.string().max(1000).optional().catch("").transform((value) => value?.trim() ?? ""),
  album: optionalText, imageUrl: z.unknown().optional().transform(safeHomeImage),
  artistId: optionalPattern(artistIdPattern), albumId: optionalPattern(albumIdPattern),
  importable: z.boolean().optional().catch(false).transform((value) => value === true), library: libraryState, context: contextSchema,
  explicit: z.boolean().optional().catch(undefined), origin: originSchema.nullable().optional().catch(null), also: alsoField,
}).refine((song) => !!song.videoId || !!song.trackId || !!song.library).transform((song): HomeSong => ({
  ...song, trackId: song.trackId ?? song.library?.trackId ?? null, importable: song.importable && !!song.videoId,
  context: songContext(song.context, song.title, song.artist),
}));

/** Keeps the valid entries of a list, dropping malformed ones instead of failing the whole page. */
function validItems<T>(value: unknown, schema: z.ZodType<T>, max: number): T[] {
  if (!Array.isArray(value)) return [];
  return value.slice(0, max * 2).flatMap((item) => {
    const result = schema.safeParse(item);
    return result.success ? [result.data] : [];
  }).slice(0, max);
}

const shelfHeader = z.object({ id: z.string().regex(/^[A-Za-z0-9_-]{1,200}$/), title: text, subtitle: optionalText,
  kind: z.enum(["cards", "artists", "songs"]), items: z.unknown() });

export function parseHome(body: unknown): HomeData {
  if (!body || typeof body !== "object") throw new Error("Home returned an invalid response.");
  const record = body as Record<string, unknown>;
  const seen = new Set<string>();
  const quickPicks = validItems(record.quickPicks, tileSchema, 8).filter((tile) => {
    const key = `${tile.kind}:${tile.id}`;
    if (seen.has(key)) return false;
    seen.add(key);
    return true;
  });
  const shelfIds = new Set<string>();
  const shelves = (Array.isArray(record.shelves) ? record.shelves.slice(0, 40) : []).flatMap((value): HomeShelf[] => {
    const header = shelfHeader.safeParse(value);
    if (!header.success || shelfIds.has(header.data.id)) return [];
    const { items, ...shelf } = header.data;
    const shelfOut: HomeShelf = shelf.kind === "songs"
      ? { ...shelf, kind: "songs", items: validItems(items, songSchema, 30) }
      : { ...shelf, kind: shelf.kind, items: validItems(items, tileSchema, 30) };
    if (!shelfOut.items.length) return [];
    shelfIds.add(shelf.id);
    return [shelfOut];
  });
  const mixes = Array.isArray(record.mixes) ? record.mixes : [];
  return { quickPicks, mixes: MIXES.filter((mix) => mixes.includes(mix.id)), shelves };
}

/** The artists a new listener can pick from. */
export async function loadStarters(fetcher: typeof fetch = fetch): Promise<HomeTile[]> {
  const response = await fetcher(STARTERS_PATH, { credentials: "same-origin", cache: "no-store", redirect: "error", signal: AbortSignal.timeout(15_000) });
  if (!response.ok) throw new Error("The artists couldn’t load.");
  const body = await response.json() as { artists?: unknown } | null;
  return validItems(body?.artists, tileSchema, 24).filter((tile) => tile.kind === "ytArtist");
}

export async function loadHome(signal?: AbortSignal, fetcher: typeof fetch = fetch): Promise<HomeData> {
  const response = await fetcher("/api/music/home", {
    method: "GET", credentials: "same-origin", mode: "cors", cache: "no-store", redirect: "error",
    signal: signal ? AbortSignal.any([signal, AbortSignal.timeout(15_000)]) : AbortSignal.timeout(15_000),
  });
  if (response.status === 401 && typeof window !== "undefined") window.dispatchEvent(new Event("mint:session-expired"));
  if (!response.ok) throw new Error(response.status === 401 ? "Your session has expired." : "Home couldn’t load. Try again.");
  return parseHome(await response.json().catch(() => null));
}

/** Natural "Show all" destination for a shelf, when there is one. */
export function shelfHref(id: string): string | null {
  if (id === "jump-back-in") return "/app/settings?section=history";
  if (id === "recently-added") return "/app/library?type=album&sort=newest";
  if (id === "top-artists") return "/app/library?type=artist";
  if (id === "liked-recent") return "/app/collection?tab=likes";
  const artist = /^(?:more-like|new-from|popular)-((?:MPLA)?UC[A-Za-z0-9_-]{1,124})$/.exec(id)?.[1];
  return artist ? `/app/artist/${artist}` : null;
}
