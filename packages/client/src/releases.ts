/** How both artist pages sort and name an artist's releases. */

export type Release = { kind?: string; album_type?: string | null; year?: string | null };

export const isSingle = (item: Release) => item.album_type === "single" || item.album_type === "ep";

export const releaseType = ({ album_type: type }: Release) => type === "single" ? "Single" : type === "ep" ? "EP" : type === "album" ? "Album" : null;

/**
 * The newest release, then the others in their listed order. Only years are known, so the first listed wins
 * within a year, and without any year nothing can be called the latest.
 */
export function artistReleases<T extends Release>(items: readonly T[]) {
  let latest: T | undefined;
  for (const item of items) if (Number(item.year) > Number(latest?.year ?? 0)) latest = item;
  const rest = items.filter((item) => item !== latest);
  return { latest, albums: rest.filter((item) => !isSingle(item)), singles: rest.filter(isSingle) };
}

export const releaseFilters = [["all", "All"], ["album", "Albums"], ["single", "Singles & EPs"]] as const;
export type ReleaseFilter = (typeof releaseFilters)[number][0];

/** Filtering is only worth offering when there are both albums and singles. */
export function hasBothKinds(items: readonly Release[]) {
  return items.some(isSingle) && items.some((item) => !isSingle(item));
}

export function filterReleases<T extends Release>(items: readonly T[], filter: ReleaseFilter): readonly T[] {
  return filter === "all" || !hasBothKinds(items) ? items : items.filter((item) => (filter === "single") === isSingle(item));
}

export function releaseLabel(item: Release) {
  const type = releaseType(item) ?? "Album";
  return item.year ? `${type} · ${item.year}` : type;
}

/** The artist page lists at most this many of each kind, so a full row means there may be more. */
const ROW = 10;
export function mayHaveMore(items: readonly Release[]) {
  const releases = items.filter((item) => item.kind === "album");
  const singles = releases.filter(isSingle).length;
  return singles >= ROW || releases.length - singles >= ROW;
}
