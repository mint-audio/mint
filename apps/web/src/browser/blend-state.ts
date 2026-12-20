import * as z from "zod";

/** Pure rules for Blends: a taste playlist merged from two to ten members, joined through an invite link. */

const memberSchema = z.object({ userId: z.string().min(1), name: z.string().max(200) });
const summaryShape = {
  id: z.string().min(1), name: z.string().max(200), status: z.enum(["pending", "active"]),
  memberCount: z.number().int().nonnegative(), members: z.array(memberSchema).max(50),
  matchPercent: z.number().min(0).max(100).nullable().optional(), trackCount: z.number().int().nonnegative(),
  artworkUrls: z.array(z.string().max(2048)).max(8).default([]), refreshedAt: z.union([z.string(), z.number()]).nullable().optional(),
  /** Missing from an older server. */ updatedAt: z.string().optional(),
};
export const blendSummarySchema = z.object(summaryShape);
export const blendTrackSchema = z.object({
  trackId: z.string().min(1), title: z.string().max(1000), artist: z.string().max(1000), album: z.string().max(1000).nullable().optional(),
  artworkUrl: z.string().max(2048).nullable().optional().transform((value) => value ?? ""), durationSec: z.number().nonnegative().nullable().optional().transform((value) => value ?? 0),
  source: z.enum(["both", "member", "discovery"]), attributedTo: z.array(z.string()).default([]), explicit: z.boolean().optional(),
});
export const blendViewSchema = z.object({
  ...summaryShape, code: z.string().min(1).max(32), creatorId: z.string().min(1), isCreator: z.boolean(),
  matchLabel: z.string().max(200).nullable().optional(),
  sharedArtists: z.array(z.object({ name: z.string().max(300), imageUrl: z.string().max(2048).nullable().optional() })).default([]),
  memberTaste: z.array(z.object({ userId: z.string().min(1), name: z.string().max(200), topArtists: z.array(z.string().max(300)).default([]) })).default([]),
  nextRefreshAt: z.union([z.string(), z.number()]).nullable().optional(),
  tracks: z.array(blendTrackSchema).max(5000).default([]),
});
export const blendListSchema = z.object({ blends: z.array(blendSummarySchema) });
export const blendPreviewSchema = z.object({
  code: z.string(), status: z.enum(["pending", "active"]).optional(), creator: memberSchema, memberCount: z.number().int().nonnegative(),
});
export type BlendSummary = z.infer<typeof blendSummarySchema>;
export type BlendView = z.infer<typeof blendViewSchema>;
export type BlendTrack = BlendView["tracks"][number];
export type BlendPreview = z.infer<typeof blendPreviewSchema>;
export type BlendMember = z.infer<typeof memberSchema>;

export const MAX_BLEND_MEMBERS = 10;

export function normalizeBlendCode(value: string) {
  return value.toUpperCase().replace(/[^A-Z0-9]/g, "").slice(0, 32);
}
export const blendJoinPath = (code: string) => `/app/blend/${encodeURIComponent(normalizeBlendCode(code))}`;
export const blendPath = (id: string) => `/app/blends/${encodeURIComponent(id)}`;
export const blendInviteLink = (origin: string, code: string) => `${origin}${blendJoinPath(code)}`;

export const blendFull = (blend: Pick<BlendSummary, "memberCount">) => blend.memberCount >= MAX_BLEND_MEMBERS;

/** "You and Sam", "You, Sam and Alex", "You, Sam, Alex and 2 more". */
export function memberNames(members: readonly BlendMember[], selfId: string) {
  const names = [...members].sort((a, b) => Number(b.userId === selfId) - Number(a.userId === selfId))
    .map((member) => member.userId === selfId ? "You" : member.name);
  if (names.length <= 1) return names[0] ?? "";
  if (names.length <= 3) return `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`;
  return `${names.slice(0, 3).join(", ")} and ${names.length - 3} more`;
}

/** The library-rail subtitle. */
export function blendSubtitle(blend: Pick<BlendSummary, "status" | "memberCount">) {
  return blend.status === "pending" ? "Blend · Invite a friend" : `Blend · ${blend.memberCount} people`;
}

export function blendTimeMs(value: string | number | null | undefined) {
  if (value === null || value === undefined) return 0;
  const ms = typeof value === "number" ? (value < 1e11 ? value * 1000 : value) : Date.parse(value);
  return Number.isFinite(ms) ? ms : 0;
}

/** Who a track came from, as a spoken/tooltip phrase. */
export function attributionLabel(track: Pick<BlendTrack, "source" | "attributedTo">, members: readonly BlendMember[], selfId: string) {
  if (track.source === "discovery") return "Picked for your Blend";
  const names = attributedMembers(track, members).map((member) => member.userId === selfId ? "you" : member.name);
  if (track.source === "both") return names.length ? `Shared taste · ${names.join(" & ")}` : "Shared taste";
  return names.length ? `From ${names[0] === "you" ? "your" : `${names[0]}’s`} taste` : "From a member’s taste";
}

/** The members to show as chips on a row: both → everyone credited; member → the credited ones; discovery → none. */
export function attributedMembers(track: Pick<BlendTrack, "source" | "attributedTo">, members: readonly BlendMember[]) {
  if (track.source === "discovery") return [];
  return track.attributedTo.map((id) => members.find((member) => member.userId === id)).filter((member): member is BlendMember => !!member);
}

export type BlendFilter = "all" | "both" | "member" | "discovery";
export function filterTracks(tracks: readonly BlendTrack[], filter: BlendFilter) {
  return filter === "all" ? [...tracks] : tracks.filter((track) => track.source === filter);
}

/** Daily refresh: how to say when the next one lands. */
export function refreshNote(view: Pick<BlendView, "nextRefreshAt" | "refreshedAt">, now: number) {
  const next = blendTimeMs(view.nextRefreshAt);
  if (next > now) {
    const hours = Math.ceil((next - now) / 3_600_000);
    return hours <= 1 ? "Updates within the hour" : hours < 24 ? `Updates in about ${hours} hours` : "Updates daily";
  }
  return view.refreshedAt ? "Updates daily" : "Your first mix is on its way";
}

export function matchTone(percent: number | null | undefined) {
  return typeof percent !== "number" ? "none" : percent >= 70 ? "high" : percent >= 40 ? "mid" : "low";
}
