// The other members, as Home shows them: who invited you and who lets you hear what they play. Browser and phone share the store; each gives it
// a way to ask the server and decides when to look again.
import * as z from "zod";
import type { AlongReport } from "./along";

const person = z.object({ userId: z.uuid(), name: z.string() });
export type Person = z.infer<typeof person>;
const invite = z.object({
  id: z.uuid(), kind: z.enum(["jam", "blend", "playlist"]), title: z.string(), from: person,
  /** Opens the Jam or Blend; a playlist has none. */
  code: z.string().nullable(),
});
export type MemberInvite = z.infer<typeof invite>;
const listener = person.extend({
  track: z.object({ id: z.uuid(), title: z.string(), artist: z.string(), artworkUrl: z.string(), explicit: z.boolean() }),
  /** They are in a Jam, so joining them means joining that. */
  jamCode: z.string().nullable(),
});
export type Listening = z.infer<typeof listener>;
const peopleSchema = z.object({
  invites: z.array(invite),
  listening: z.array(listener).default([]),
  /** Who has a photo, and its name on the server. */
  photos: z.record(z.string(), z.uuid()).default({}),
  /** `shareArtists` is missing on a server from before profiles had a page. */
  me: z.object({ name: z.string(), shareListening: z.boolean(), shareArtists: z.boolean().optional() }).nullable().default(null),
});
export type People = z.infer<typeof peopleSchema>;

export const PEOPLE_EVERY_MS = 30_000;
export const photoPath = (people: People | null, userId: string) => people?.photos[userId] ? `/api/photos/${people.photos[userId]}` : null;

/** The words both apps use for sharing what you play. */
export const SHARE_LISTENING = { title: "Show what I’m playing", detail: "People on this Mint see your song and can join in. Never in a private session." };

/** What a player playing along with someone needs to know; null when there is nothing to follow. */
export async function memberPlaying(ask: (path: string) => Promise<unknown>, id: string): Promise<Omit<AlongReport, "id"> | null> {
  const body = await ask(`/api/people/${encodeURIComponent(id)}/playing`) as { playing?: Omit<AlongReport, "id"> | null } | null;
  return body?.playing ?? null;
}

/** What follows the name of whoever sent it. */
export const inviteText = ({ kind, title }: Pick<MemberInvite, "kind" | "title">) =>
  kind === "jam" ? `invited you to the Jam “${title}”` : kind === "blend" ? "wants to make a Blend with you" : `invited you to the playlist “${title}”`;

type Ask = (path: string, method?: string, body?: unknown) => Promise<unknown>;

export function createPeople(ask: Ask) {
  let people: People | null = null, turn = 0, missing = false;
  let known: Set<string> | undefined;
  const listeners = new Set<() => void>();
  async function load(): Promise<MemberInvite[]> {
    if (missing) return [];
    const mine = ++turn;
    let body: unknown;
    try { body = await ask("/api/people"); }
    catch (error) {
      // A server from before this has no such page.
      if ((error as { status?: number }).status === 404) missing = true;
      return [];
    }
    const read = peopleSchema.safeParse(body);
    if (mine !== turn || !read.success) return [];
    const fresh = known ? read.data.invites.filter(({ id }) => !known!.has(id)) : [];
    known = new Set(read.data.invites.map(({ id }) => id));
    if (JSON.stringify(read.data) !== JSON.stringify(people)) {
      people = read.data;
      for (const listen of listeners) listen();
    }
    return fresh;
  }
  return {
    get: () => people,
    subscribe(listen: () => void) { listeners.add(listen); return () => { listeners.delete(listen); }; },
    /** Looks again, and gives the invites that were not there last time. A failed look keeps what was known. */
    load,
    /** Whether someone on the list still plays, as it may be half a minute old. */
    async stillPlaying(id: string) {
      const playing = !!(await memberPlaying(ask, id))?.playing;
      if (!playing) await load();
      return playing;
    },
    async saveProfile(change: { name?: string; shareListening?: boolean; shareArtists?: boolean }) { await ask("/api/profile", "PATCH", change); await load(); },
    async removePhoto() { await ask("/api/profile/photo", "DELETE"); await load(); },
    /** Asks someone into a Jam or Blend you are in. */
    async invite(kind: "jam" | "blend", id: string, userId: string) { await ask("/api/people/invites", "POST", { kind, id, userId }); },
    /** Says yes to a playlist, or no to anything. Jams and Blends are joined with their code, on their own page. */
    async answer({ id, kind }: MemberInvite, accept: boolean) {
      if (kind === "playlist") await ask(`/api/music/collections/${encodeURIComponent(id)}/invitation`, "POST", { accept });
      else await ask(`/api/people/invites/${encodeURIComponent(id)}`, "DELETE");
      await load();
    },
  };
}
export type PeopleStore = ReturnType<typeof createPeople>;
