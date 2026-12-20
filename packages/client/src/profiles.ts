// Every member's own page, and following each other. Both apps read the same answers and use the same words.
import * as z from "zod";

const member = z.object({ userId: z.uuid(), name: z.string(), me: z.boolean(), following: z.boolean(), followers: z.number(), /** Public ones; missing from an older server. */ playlists: z.number().optional() });
/** Somebody in a list of people. */
export type Member = z.infer<typeof member>;
const shown = z.object({
  /** Whose it is; missing from an older server. */ ownerName: z.string().optional(),
  id: z.uuid(), title: z.string(), description: z.string(), artworkUrl: z.string().nullable(), artworkUrls: z.array(z.string()),
  songs: z.number(), /** It is in your library already. */ saved: z.boolean(),
});
export type ShownPlaylist = z.infer<typeof shown>;
const profile = member.extend({
  /** How many people they follow. */
  follows: z.number(), since: z.number(), playlists: z.array(shown), artists: z.array(z.object({ name: z.string(), artworkUrl: z.string() })),
});
export type Profile = z.infer<typeof profile>;
const found = z.object({ people: z.array(member), playlists: z.array(shown).default([]) });
/** People and public playlists with that name. */
export type Found = z.infer<typeof found>;
/** `name` is whose list it is, and missing when it is your own. */
const people = z.object({ name: z.string().nullish().transform(name => name ?? undefined), people: z.array(member) });
export type Around = "followers" | "following";

const part = encodeURIComponent;
export const profileApi = (id: string) => `/api/people/${part(id)}`;
export const followApi = (id: string) => `${profileApi(id)}/follow`;
export const aroundApi = (id: string, around: Around) => `${profileApi(id)}/${around}`;
/** Everybody on this Mint. */
export const everyoneApi = "/api/people/all";
/** Empty for a single letter, which would match nearly everyone. */
export const findPeopleApi = (typed: string) => typed.trim().length < 2 ? "" : `/api/people/find?q=${part(typed.trim().slice(0, 100))}`;

/** Null for an answer this app can't read. */
export const readProfile = (body: unknown): Profile | null => profile.safeParse(body).data ?? null;
export const readPeople = (body: unknown): { name?: string; people: Member[] } => people.safeParse(body).data ?? { people: [] };

export const readFound = (body: unknown): Found => found.safeParse(body).data ?? { people: [], playlists: [] };

const count = (n: number, one: string, many = `${one}s`) => `${n.toLocaleString()} ${n === 1 ? one : many}`;
export const followersText = (n: number) => count(n, "follower");
export const followingText = (n: number) => `${n.toLocaleString()} following`;
export const playlistsText = (n: number) => count(n, "playlist");
/** The line under somebody in a list. */
export const memberText = ({ me, followers, playlists }: Member) => me ? "You" : [...(playlists ? [playlistsText(playlists)] : []), followersText(followers)].join(" · ");
export const PEOPLE = { title: "People", detail: "Everyone on this Mint. Open somebody to see their playlists, or follow them.", alone: "It’s just you here for now." };
export const aroundTitle = (around: Around, name = "") => around === "followers" ? `${name ? `${name}’s followers` : "Followers"}` : name ? `${name} follows` : "Following";
export const aroundEmpty = (around: Around, me: boolean) => around === "followers" ? "No followers yet." : me ? "You don’t follow anyone yet. Find people in Search." : "Not following anyone yet.";

/** The words both apps use. */
export const SHARE_ARTISTS = { title: "Show my top artists", detail: "The artists you played most in the last four weeks, on your profile." };
export const SHOW_PLAYLISTS = { title: "Public playlists", detail: "Everyone on this Mint can find, play and save a public playlist, and only you can change it. A private one is for you and the people you share it with.", none: "You have no playlists yet." };
export const showLabel = (on: boolean) => on ? "Make private" : "Make public";
export const showDone = (on: boolean) => on ? "Public: everyone on this Mint can find and play it" : "Private: only you and the people you share it with. Whoever saved it keeps it.";
export const emptyProfile = (me: boolean, name: string) => me ? "Your public playlists show here." : `${name} has no public playlists yet.`;
/** Whether the owner of a playlist can make it public or private. Smart ones always stay private; an older server says nothing. */
export const canShow = (playlist: { role: string; rules?: unknown; onProfile?: boolean }) => playlist.role === "owner" && !playlist.rules && playlist.onProfile !== undefined;
/** What a playlist is, above or below its title. */
export const playlistKind = (playlist: { role: string; rules?: unknown; onProfile?: boolean }) => playlist.rules ? "Smart playlist" : canShow(playlist) ? playlist.onProfile ? "Public playlist" : "Private playlist" : "Playlist";
