/** What a listener wants more and less of, shared by everything on web and phone that picks music. */

/** Songs and artists the listener blocked, from `/api/music/preferences`. */
export type Blocks = { exclusions?: readonly string[]; excludedArtists?: readonly string[] };

const COMMA_NAMES = /^(Tyler, The Creator|Earth, Wind & Fire|Crosby, Stills, Nash(?: & Young)?)(?:, |$)/;
/** The name an artist is blocked under: the lead artist, as the server's `taste::artist_key`, though some databases only lowercase A to Z. */
export const artistKey = (artist: string) => (COMMA_NAMES.exec(artist)?.[1] ?? artist.split(", ")[0]!).trim().toLowerCase();

/** Whether the listener blocked this song or artist, so Mint mustn't choose it. What a listener opens themselves always plays in full. */
export function blocked({ exclusions, excludedArtists }: Blocks, { id, artist }: { id?: string | null; artist?: string | null }) {
  return !!id && !!exclusions?.includes(id) || !!artist && !!excludedArtists?.length && excludedArtists.some((key) => key.toLowerCase() === artistKey(artist));
}

export type BlockTarget = "song" | "artist";
export const blockPath = (trackId: string, target: BlockTarget) => `/api/music/exclusions/${encodeURIComponent(trackId)}${target === "artist" ? "/artist" : ""}`;
export const blockLabel = (target: BlockTarget, on: boolean) => on ? `Recommend this ${target} again` : `Don’t recommend this ${target}`;
export const blockDone = (title: string, on: boolean) => on ? `Mint won’t pick ${title} for you` : `Mint can pick ${title} again`;

/** Keeps every song that is in a playlist now out of what Mint picks, or lets them back in. */
export const playlistBlockPath = (id: string) => `/api/music/collections/${encodeURIComponent(id)}/exclusions`;
/** Whether all these songs are kept out, which makes the playlist count as kept out. */
export function allBlocked({ exclusions }: Blocks, ids: readonly string[]) {
  const out = new Set(exclusions);
  return ids.length > 0 && ids.every((id) => out.has(id));
}
export const playlistBlockLabel = (on: boolean) => on ? "Recommend these songs again" : "Don’t recommend these songs";
export const playlistBlockDone = (on: boolean) => on ? "Mint won’t pick songs from this playlist for you" : "Mint can pick these songs again";
