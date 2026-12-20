import * as z from "zod";

/** Pure rules for Jams: shared listening sessions whose playhead lives on the server. */

const entryIdSchema = z.union([z.number().int(), z.string().min(1)]).transform(String);
export const jamMemberSchema = z.object({
  userId: z.string().min(1), name: z.string().max(200), role: z.enum(["host", "guest"]), joinedAt: z.union([z.string(), z.number()]).optional(),
  audioDevice: z.object({ id: z.string(), name: z.string().max(200) }).nullable().optional(),
});
export const jamEntrySchema = z.object({
  entryId: entryIdSchema, trackId: z.string().min(1), title: z.string().max(1000), artist: z.string().max(1000),
  artworkUrl: z.string().max(2048).nullable().optional(), durationSec: z.number().nonnegative().nullable().optional(), explicit: z.boolean().optional(),
  addedBy: z.object({ userId: z.string(), name: z.string().max(200) }), addedAt: z.union([z.string(), z.number()]).optional(),
});
export const jamViewSchema = z.object({
  id: z.string().min(1), code: z.string().min(1).max(32), name: z.string().max(200), hostId: z.string().min(1),
  isHost: z.boolean(), nextHostId: z.string().nullable().optional(), role: z.enum(["host", "guest"]),
  settings: z.object({ guestsCanAdd: z.boolean(), guestsCanControl: z.boolean(), visitorsCanAdd: z.boolean().optional() }),
  members: z.array(jamMemberSchema).max(500), queue: z.array(jamEntrySchema).max(5000),
  playback: z.object({ entryId: entryIdSchema.nullable(), playing: z.boolean(), positionMs: z.number().nonnegative(), updatedAtMs: z.number() }),
  /** The emoji members can send; missing on an older server. */
  reactions: z.array(z.string().max(16)).max(10).optional(),
  serverNowMs: z.number(), revision: z.number().int().nonnegative(), expiresAt: z.union([z.string(), z.number()]).nullable().optional(),
});
export type JamView = z.infer<typeof jamViewSchema>;
export type JamEntry = JamView["queue"][number];
export type JamMember = JamView["members"][number];
export type JamPlayback = JamView["playback"];

/** A drift smaller than this is inaudible and never corrected; larger corrections risk seek loops with network jitter. */
export const DRIFT_THRESHOLD_MS = 400;
/** After the local player is asked to seek, further corrections wait for it to land. */
export const SEEK_LOCK_MS = 2500;
/** How long a locally finished entry keeps outranking server state that has not caught up with the "ended" report. */
export const ENDED_GRACE_MS = 6000;
/** A song this far past its end was finished by nobody: whoever played it left, slept or couldn't play it. */
export const ABANDONED_MS = 3000;

export function expectedPositionMs(playback: Pick<JamPlayback, "playing" | "positionMs" | "updatedAtMs">, serverNowMs: number, durationMs?: number | null) {
  const elapsed = playback.playing ? Math.max(0, serverNowMs - playback.updatedAtMs) : 0;
  const position = playback.positionMs + elapsed;
  return durationMs && durationMs > 0 ? Math.min(position, durationMs) : position;
}

export type SeekLock = { until: number; target: number } | null;
export const seekLock = (now: number, target: number): SeekLock => ({ until: now + SEEK_LOCK_MS, target });

export type DriftAction = "none" | "seek" | "play" | "pause";

/** What the local player must do to follow the Jam. Never seeks while a previous seek is settling. */
export function driftDecision(input: {
  expectedMs: number; localMs: number; jamPlaying: boolean; localPlaying: boolean; lock: SeekLock; now: number; transitioning?: boolean;
}): DriftAction {
  if (input.transitioning) return "none";
  if (input.jamPlaying !== input.localPlaying) return input.jamPlaying ? "play" : "pause";
  // A fresh seek elsewhere in the track (expected moved beyond what elapsed time explains) must not wait for the old one to settle.
  const elapsed = input.lock ? input.now - (input.lock.until - SEEK_LOCK_MS) : 0;
  const settling = input.lock && input.now < input.lock.until
    && input.expectedMs >= input.lock.target - DRIFT_THRESHOLD_MS && input.expectedMs <= input.lock.target + elapsed + DRIFT_THRESHOLD_MS;
  if (settling) return "none";
  return Math.abs(input.expectedMs - input.localMs) > DRIFT_THRESHOLD_MS ? "seek" : "none";
}

/** Newer revisions win; the same revision never re-applies, so a late response cannot rewind the Jam. */
export function isStale(current: { id: string; revision: number } | null, incoming: { id: string; revision: number }) {
  return !!current && current.id === incoming.id && incoming.revision <= current.revision;
}

export type MemberEvent = { kind: "joined" | "left"; member: JamMember };

export function diffMembers(previous: readonly JamMember[], next: readonly JamMember[], selfId: string): MemberEvent[] {
  const before = new Set(previous.map((member) => member.userId)), after = new Set(next.map((member) => member.userId));
  return [
    ...next.filter((member) => !before.has(member.userId) && member.userId !== selfId).map((member) => ({ kind: "joined" as const, member })),
    ...previous.filter((member) => !after.has(member.userId) && member.userId !== selfId).map((member) => ({ kind: "left" as const, member })),
  ];
}

/** Who takes over when this host leaves; without anyone, or on an older server, leaving ends the Jam. */
export const nextHost = <M extends { userId: string }>(jam: { isHost: boolean; nextHostId?: string | null; members: readonly M[] }) =>
  jam.isHost && jam.nextHostId ? jam.members.find((member) => member.userId === jam.nextHostId) : undefined;

export const canControl = (jam: Pick<JamView, "isHost" | "settings">) => jam.isHost || jam.settings.guestsCanControl;
export const canAdd = (jam: Pick<JamView, "isHost" | "settings">) => jam.isHost || jam.settings.guestsCanAdd;
/** Moving and removing a queued song, as the server allows it: the host any, a guest who may add songs only their own. */
export const canEdit = (jam: Pick<JamView, "isHost" | "settings">, entry: Pick<JamEntry, "addedBy">, selfId: string) =>
  jam.isHost || (jam.settings.guestsCanAdd && entry.addedBy.userId === selfId);

/** The most songs one request may add. */
export const JAM_MAX_SONGS = 500;

/**
 * What playing from a list brings into a Jam: all of it, or from the tapped song on. A guest who can't choose what plays
 * only adds, so a tap there means that one song.
 */
export function jamPick<T>(tracks: readonly T[], tapped: number | undefined, control: boolean): T[] {
  const start = tapped ?? 0;
  return tracks.slice(start, start + (tapped !== undefined && !control ? 1 : JAM_MAX_SONGS));
}

export type JamSeedStep =
  | { path: "queue"; body: { op: "replace"; trackIds: string[]; startIndex: number } }
  | { path: "playback"; body: { action: "seek" | "pause"; positionMs: number } };

type Seeded = { queue: readonly { entryId: unknown; trackId: string }[]; playback: { entryId: unknown } };

/** Sends what makes a new Jam go on with what its host was playing; the playing song comes first. */
export async function seedJam(trackIds: readonly string[], at: { positionMs: number; playing: boolean } | null, send: (step: JamSeedStep) => Promise<Seeded>) {
  const songs = [...new Set(trackIds)].slice(0, JAM_MAX_SONGS);
  if (!songs.length) return;
  const { queue, playback } = await send({ path: "queue", body: { op: "replace", trackIds: songs, startIndex: 0 } });
  // A song that can't join a Jam is left out, and its position says nothing about the next one.
  const kept = queue.find((entry) => entry.entryId === playback.entryId)?.trackId === songs[0];
  const positionMs = kept ? Math.round(at?.positionMs ?? 0) : 0;
  if (positionMs > 1000) await send({ path: "playback", body: { action: "seek", positionMs } });
  if (at && !at.playing) await send({ path: "playback", body: { action: "pause", positionMs } });
}

/**
 * "Put `moving` before `before`", as the player queue asks, in the Jam's terms. Moving a guest's own song one later arrives
 * as moving the next person's song up, so when only the other one is theirs, that one moves instead. Null when neither is.
 */
export function jamMove(jam: JamView, selfId: string, moving: string, before: string, after = false): { entryId: string; toIndex: number } | null {
  const from = jam.queue.findIndex((entry) => entry.entryId === moving), to = jam.queue.findIndex((entry) => entry.entryId === before);
  if (from < 0 || to < 0) return null;
  if (canEdit(jam, jam.queue[from]!, selfId)) return { entryId: moving, toIndex: to - (from < to ? 1 : 0) + (after ? 1 : 0) };
  return from === to + 1 && canEdit(jam, jam.queue[to]!, selfId) ? { entryId: before, toIndex: from } : null;
}

/** How the locally loaded queue must change to match the Jam's. */
export type QueuePlan = { kind: "same" } | { kind: "append"; entries: JamEntry[] } | { kind: "reload" };

export function planQueueSync(loaded: readonly string[], queue: readonly JamEntry[]): QueuePlan {
  if (loaded.length === queue.length && loaded.every((id, index) => queue[index]!.entryId === id)) return { kind: "same" };
  if (loaded.length && queue.length > loaded.length && loaded.every((id, index) => queue[index]!.entryId === id)) {
    return { kind: "append", entries: queue.slice(loaded.length) };
  }
  return { kind: "reload" };
}

export function entryDurationMs(entry: JamEntry | undefined) {
  return entry?.durationSec ? entry.durationSec * 1000 : null;
}

/** What an invite shows before joining; the host comes first. */
export const jamPreviewSchema = z.object({
  id: z.string().min(1), name: z.string(), hostId: z.string(), guestsCanAdd: z.boolean(),
  members: z.array(z.object({ userId: z.string(), name: z.string() })),
});
export type JamPreview = z.infer<typeof jamPreviewSchema>;

/** One emoji on its way to everyone; `from` is the device that sent it. */
export type JamReaction = { id: number; emoji: string; from: string };

/** The reactions this device has yet to show, and the newest one to ask after next time. */
export function freshReactions(reacted: readonly JamReaction[] | undefined, seen: number, self: string) {
  const fresh = (reacted ?? []).filter((reaction) => reaction.id > seen);
  return { seen: Math.max(seen, ...fresh.map((reaction) => reaction.id)), emoji: fresh.filter((reaction) => reaction.from !== self).map((reaction) => reaction.emoji) };
}

/** What someone without an account sees of a Jam: the playing song and what comes after it. Closed while the host lets no visitors in. */
export const jamVisitSchema = z.union([
  z.object({
    open: z.literal(true), name: z.string(), hostName: z.string(), playing: z.boolean(),
    queue: z.array(z.object({
      entryId: entryIdSchema, current: z.boolean(), title: z.string(), artist: z.string(), artworkUrl: z.string().nullable(), addedBy: z.string(), explicit: z.boolean().optional(),
    })),
  }),
  z.object({ open: z.literal(false) }),
]);
export type JamVisit = z.infer<typeof jamVisitSchema>;

/** "Ada, Bo and 2 more" */
export function peopleLine(people: readonly { name: string }[]) {
  const names = people.map((person) => person.name), more = names.length - 3;
  if (more > 0) return `${names.slice(0, 3).join(", ")} and ${more} more`;
  return names.length > 1 ? `${names.slice(0, -1).join(", ")} and ${names.at(-1)}` : names.join("");
}

export const CODE_ALPHABET = /[^A-Z0-9]/g;
/** Join codes are typed or pasted with spaces and dashes; the server compares the bare characters. */
export function normalizeCode(value: string) {
  return value.toUpperCase().replace(CODE_ALPHABET, "").slice(0, 16);
}

export function jamPath(code: string) {
  return `/app/jam/${encodeURIComponent(normalizeCode(code))}`;
}

export function inviteLink(origin: string, code: string) {
  return `${origin}${jamPath(code)}`;
}

export function displayCode(code: string) {
  const bare = normalizeCode(code);
  return bare.length > 4 ? `${bare.slice(0, Math.ceil(bare.length / 2))} ${bare.slice(Math.ceil(bare.length / 2))}` : bare;
}

export function initialOf(name: string) {
  return ([...name.trim()][0] ?? "?").toUpperCase();
}

/** A stable hue per person so avatars stay recognisable between sessions. */
export function avatarHue(userId: string) {
  let hash = 0;
  for (const char of userId) hash = (hash * 31 + char.charCodeAt(0)) >>> 0;
  return hash % 360;
}

/** The index of the entry the Jam is playing, or -1. */
export function playingIndex(jam: Pick<JamView, "queue" | "playback">) {
  return jam.playback.entryId ? jam.queue.findIndex((entry) => entry.entryId === jam.playback.entryId) : -1;
}

/** The queue index the local player is on, given the engine's windowed queue. */
export function localQueueIndex(state: { queue: readonly { queueId?: string }[]; queueOffset: number; track: { queueId?: string } | null }) {
  const id = state.track?.queueId;
  if (!id) return -1;
  const at = state.queue.findIndex((item) => item.queueId === id);
  return at < 0 ? -1 : state.queueOffset + at;
}

/** Whether a track change or stop looks like the local track playing out (not a manual skip). */
export function finishedNaturally(previous: { time: number; duration: number }) {
  return previous.duration > 0 && previous.time >= previous.duration - 6000;
}
