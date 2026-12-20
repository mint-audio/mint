import * as z from "zod";

export const spotifyImportStatusSchema = z.enum(["authorizing", "scanning", "ready", "running", "done", "failed", "cancelled"]);
export const spotifyImportErrorKindSchema = z.enum(["rate_limited", "denied", "expired", "unavailable"]);
export const spotifyImportSourceStateSchema = z.enum(["ready", "pending", "fetched", "empty", "unavailable", "rate_limited", "failed"]);
export const spotifyImportProviderSchema = z.enum(["spotify", "youtube", "list"]);
/** A plugin that brings music over from another service: from links, or for people who sign in there. */
export const importServiceSchema = z.object({ id: z.string(), name: z.string(), links: z.boolean(), example: z.string().nullable(), account: z.boolean() });
export const spotifyImportSummarySchema = z.object({
  id: z.uuid(), provider: spotifyImportProviderSchema.default("spotify"),
  /** The service it came from, by name. Servers from before plugins leave it out. */
  service: z.string().nullable().default(null), status: spotifyImportStatusSchema, error: z.string().nullable(), errorKind: spotifyImportErrorKindSchema.nullable().default(null), createdAt: z.string(),
  counts: z.object({ pending: z.number().int(), imported: z.number().int(), failed: z.number().int() }),
});
export const spotifyImportOverviewSchema = z.object({
  offer: z.boolean(), imports: z.array(spotifyImportSummarySchema),
  providers: z.object({ spotify: z.boolean(), youtube: z.boolean() }).default({ spotify: false, youtube: false }),
  services: z.array(importServiceSchema).default([]),
  /** Playlist links, pasted songs and files; older servers leave it out. */
  lists: z.boolean().default(false),
});
export const spotifyImportDetailSchema = spotifyImportSummarySchema.extend({
  sources: z.array(z.object({
    id: z.uuid(), kind: z.enum(["liked", "album", "playlist", "plays"]), title: z.string(), owner: z.string().nullable(),
    total: z.number().int(), selected: z.boolean(),
    state: spotifyImportSourceStateSchema.default("ready"), error: z.string().nullable().default(null),
  })),
  failed: z.array(z.object({
    id: z.uuid(), kind: z.enum(["song", "album"]), title: z.string(), artists: z.array(z.string()), album: z.string().nullable(),
    reason: z.string().nullable(), canAttachSource: z.boolean(), canRetry: z.boolean().default(false), source: z.string().nullable(),
  })),
});
export const spotifyImportStartSchema = z.object({ url: z.url(), importId: z.uuid() });
export const spotifyImportUploadGrantSchema = z.object({ url: z.url(), token: z.string().min(1).max(2000), maxBytes: z.number().int().positive() });

export type ImportService = z.infer<typeof importServiceSchema>;
export type SpotifyImportProvider = z.infer<typeof spotifyImportProviderSchema>;
export type SpotifyImportSummary = z.infer<typeof spotifyImportSummarySchema>;
export type SpotifyImportOverview = z.infer<typeof spotifyImportOverviewSchema>;
export type SpotifyImportDetail = z.infer<typeof spotifyImportDetailSchema>;

/** The services people can bring music from. Servers from before plugins read Spotify themselves. */
export function importServices(overview?: { services?: ImportService[]; configured?: boolean; lists?: boolean; providers?: { spotify: boolean } } | null): ImportService[] {
  if (!overview) return [];
  return overview.services ?? [{ id: "spotify", name: "Spotify", links: !!overview.lists, example: "https://open.spotify.com/playlist/…", account: !!(overview.providers?.spotify ?? overview.configured) }];
}

/** "Spotify or YouTube". */
export const anyOf = (names: string[]) => names.length < 2 ? names[0] ?? "" : `${names.slice(0, -1).join(", ")} or ${names.at(-1)}`;

/** What to say above the one box that takes links, songs and files. */
export function bringText(services: ImportService[]) {
  const links = services.filter((service) => service.links);
  return {
    label: links.length ? "Playlist link or songs" : "Your songs",
    text: `${links.length ? `Paste a link to a public ${anyOf(links.map((service) => service.name))} playlist, or a list of songs.` : "Paste a list of songs."} You can also choose files another app exported. Spotify’s history files bring your old plays too.`,
    placeholder: links.length ? `${links.find((service) => service.example)?.example ?? "Playlist link"}\n\nor one song on each line:\nArtist - Title` : "One song on each line:\nArtist - Title",
  };
}

/** What an empty Home offers: bringing music over, or how far that has got. Nothing where imports are off. */
export function importInvite(overview?: { lists?: boolean; providers?: { spotify: boolean; youtube: boolean }; services?: ImportService[]; imports?: Pick<SpotifyImportSummary, "status" | "counts">[] } | null) {
  if (!overview?.imports) return null;
  const running = overview.imports.find((item) => item.status === "running");
  if (running) {
    const { imported, pending, failed } = running.counts;
    return `Adding your music · ${imported + failed} of ${imported + failed + pending}`;
  }
  return overview.lists || overview.services?.some((service) => service.account) || overview.providers?.spotify || overview.providers?.youtube ? "Bring your playlists" : null;
}
