import type { SpotifyImportDetail, SpotifyImportProvider, SpotifyImportSummary } from "@mint/client";
import { currentSources } from "@mint/client/plugins";

type Counts = SpotifyImportSummary["counts"];
type Status = SpotifyImportSummary["status"];

/** `service` is the name of the plugin it came through; servers from before plugins leave it out. */
type From = { provider: SpotifyImportProvider; service?: string | null };

/** The name members know each source by. Past imports that signed in elsewhere are named after the catalog. */
export const providerName = ({ provider, service }: From) => service ? service : provider === "list" ? "Your songs" : provider === "spotify" ? "Spotify" : currentSources().catalog ?? "Another service";

export const FAILED_PAGE_SIZE = 300;

export const isImportActive = (status: Status) => status === "scanning" || status === "authorizing" || status === "running";

export const sourceKindLabel = (kind: SpotifyImportDetail["sources"][number]["kind"]) => kind === "liked" ? "Liked songs" : kind === "plays" ? "Plays" : kind === "album" ? "Album" : "Playlist";

const total = (counts: Counts) => counts.pending + counts.imported + counts.failed;

export function importProgress({ counts }: { counts: Counts }) {
  const parts = [`${counts.imported} of ${total(counts)} imported`];
  if (counts.pending) parts.push(`${counts.pending} waiting`);
  if (counts.failed) parts.push(`${counts.failed} couldn't be imported`);
  return parts.join(" · ");
}

export function importHeadline(item: From & { status: Status; counts: Counts }) {
  const name = providerName(item);
  switch (item.status) {
    case "authorizing": return `Waiting for ${name}`;
    case "scanning": return `Reading your ${name} library`;
    case "ready": return "Ready to choose what to import";
    case "running": return `Importing · ${importProgress(item)}`;
    case "done": return `Finished · ${importProgress(item)}`;
    case "failed": return `Couldn't read your ${name} library`;
    default: return "Cancelled";
  }
}

export const importTone = (status: Status) => status === "failed" ? "danger" : status === "done" ? "positive" : status === "cancelled" ? "neutral" : "warning";

export const failedListNote = (shown: number, totalFailed: number) =>
  shown >= totalFailed ? null : `Showing ${shown} of ${totalFailed} that couldn't be imported.`;

export const nextFailedLimit = (shown: number, totalFailed: number) => shown >= totalFailed ? null : shown + FAILED_PAGE_SIZE;

/** Maps the Settings return query written by the OAuth callback to the import to open and any notice. */
export function importReturnState(params: { get(name: string): string | null }) {
  const id = params.get("spotify_import");
  return {
    importId: id && /^[0-9a-f-]{36}$/i.test(id) ? id : null,
    error: params.get("spotify_import_error") ? "Your account could not be connected. Try again." : null,
  };
}
