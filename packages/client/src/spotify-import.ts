import * as z from "zod";

export const spotifyImportStatusSchema = z.enum(["authorizing", "scanning", "ready", "running", "done", "failed", "cancelled"]);
export const spotifyImportErrorKindSchema = z.enum(["rate_limited", "denied", "expired", "unavailable"]);
export const spotifyImportSourceStateSchema = z.enum(["ready", "pending", "fetched", "empty", "unavailable", "rate_limited", "failed"]);
export const spotifyImportProviderSchema = z.enum(["spotify", "youtube", "list"]);
export const spotifyImportSummarySchema = z.object({
  id: z.uuid(), provider: spotifyImportProviderSchema.default("spotify"), status: spotifyImportStatusSchema, error: z.string().nullable(), errorKind: spotifyImportErrorKindSchema.nullable().default(null), createdAt: z.string(),
  counts: z.object({ pending: z.number().int(), imported: z.number().int(), failed: z.number().int() }),
});
export const spotifyImportOverviewSchema = z.object({
  offer: z.boolean(), imports: z.array(spotifyImportSummarySchema),
  providers: z.object({ spotify: z.boolean(), youtube: z.boolean() }).default({ spotify: false, youtube: false }),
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

export type SpotifyImportProvider = z.infer<typeof spotifyImportProviderSchema>;
export type SpotifyImportSummary = z.infer<typeof spotifyImportSummarySchema>;
export type SpotifyImportOverview = z.infer<typeof spotifyImportOverviewSchema>;
export type SpotifyImportDetail = z.infer<typeof spotifyImportDetailSchema>;

/** What an empty Home offers: bringing music over, or how far that has got. Nothing where imports are off. */
export function importInvite(overview?: { lists?: boolean; providers?: { spotify: boolean; youtube: boolean }; imports?: Pick<SpotifyImportSummary, "status" | "counts">[] } | null) {
  if (!overview?.imports) return null;
  const running = overview.imports.find((item) => item.status === "running");
  if (running) {
    const { imported, pending, failed } = running.counts;
    return `Adding your music · ${imported + failed} of ${imported + failed + pending}`;
  }
  return overview.lists || overview.providers?.spotify || overview.providers?.youtube ? "Bring your playlists" : null;
}
