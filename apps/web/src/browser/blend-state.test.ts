import assert from "node:assert/strict";
import test from "node:test";
import {
  attributedMembers, attributionLabel, blendFull, blendInviteLink, blendSubtitle, blendViewSchema, filterTracks, memberNames, normalizeBlendCode, refreshNote,
  type BlendTrack,
} from "./blend-state";
import { browserRoute } from "./routes";

const me = { userId: "u1", name: "Mia" }, sam = { userId: "u2", name: "Sam" }, alex = { userId: "u3", name: "Alex" };
const track = (source: BlendTrack["source"], attributedTo: string[]): BlendTrack =>
  ({ trackId: `t-${source}-${attributedTo.join("")}`, title: "T", artist: "A", album: null, artworkUrl: "", durationSec: 0, source, attributedTo });

test("parses a BlendView and tolerates missing optional arrays", () => {
  const view = blendViewSchema.parse({
    id: "b1", name: "Mia + Sam", status: "active", memberCount: 2, members: [me, sam], matchPercent: 72, trackCount: 1, artworkUrls: [], refreshedAt: null,
    code: "ABC123", creatorId: "u1", isCreator: true, matchLabel: "Close match", tracks: [{ trackId: "t", title: "S", artist: "A", artworkUrl: null, durationSec: null, source: "both", attributedTo: ["u1", "u2"] }],
  });
  assert.equal(view.tracks[0]!.artworkUrl, "");
  assert.deepEqual(view.sharedArtists, []);
  assert.equal(blendViewSchema.safeParse({ ...view, status: "weird" }).success, false);
});

test("codes normalise and invite links use the join route", () => {
  assert.equal(normalizeBlendCode("ab-c 12"), "ABC12");
  assert.equal(blendInviteLink("https://mint.test", "ab-c12"), "https://mint.test/app/blend/ABC12");
  assert.equal(blendFull({ memberCount: 10 }), true);
  assert.equal(blendFull({ memberCount: 9 }), false);
});

test("member names put you first and cap the list", () => {
  assert.equal(memberNames([sam, me], "u1"), "You and Sam");
  assert.equal(memberNames([me, sam, alex], "u1"), "You, Sam and Alex");
  assert.equal(memberNames([me, sam, alex, { userId: "u4", name: "Z" }, { userId: "u5", name: "Y" }], "u1"), "You, Sam, Alex and 2 more");
});

test("attribution describes whose taste a song came from", () => {
  const members = [me, sam];
  assert.equal(attributionLabel(track("discovery", []), members, "u1"), "Picked for your Blend");
  assert.equal(attributionLabel(track("member", ["u2"]), members, "u1"), "From Sam’s taste");
  assert.equal(attributionLabel(track("member", ["u1"]), members, "u1"), "From your taste");
  assert.equal(attributionLabel(track("both", ["u1", "u2"]), members, "u1"), "Shared taste · you & Sam");
  assert.deepEqual(attributedMembers(track("member", ["gone", "u2"]), members), [sam]);
  assert.deepEqual(attributedMembers(track("discovery", ["u1"]), members), []);
});

test("filters tracks by source", () => {
  const all = [track("both", ["u1", "u2"]), track("member", ["u1"]), track("discovery", [])];
  assert.equal(filterTracks(all, "all").length, 3);
  assert.deepEqual(filterTracks(all, "discovery").map((t) => t.source), ["discovery"]);
});

test("refresh note reflects the daily schedule", () => {
  const now = Date.parse("2026-01-01T00:00:00Z");
  assert.equal(refreshNote({ nextRefreshAt: new Date(now + 5 * 3_600_000).toISOString(), refreshedAt: null }, now), "Updates in about 5 hours");
  assert.equal(refreshNote({ nextRefreshAt: null, refreshedAt: null }, now), "Your first mix is on its way");
  assert.equal(refreshNote({ nextRefreshAt: null, refreshedAt: "2025-12-31T00:00:00Z" }, now), "Updates daily");
});

test("a playlist's share link opens its invite, not a playlist", () => {
  assert.deepEqual(browserRoute("/app/playlist/abcdefgh2345", new URLSearchParams(), false), { kind: "playlist-join", code: "ABCDEFGH2345" });
  assert.equal(browserRoute("/app/playlist/abc", new URLSearchParams(), false).kind, "not-found");
});

test("Blends route to join and detail pages", () => {
  assert.deepEqual(browserRoute("/app/blend/ab-c123", new URLSearchParams(), false), { kind: "blend-join", code: "ABC123" });
  assert.deepEqual(browserRoute("/app/blends/b_1-2", new URLSearchParams(), false), { kind: "blend", id: "b_1-2" });
  assert.equal(browserRoute("/app/blends/a/b", new URLSearchParams(), false).kind, "not-found");
});

test("Blends say what they are waiting for", () => {
  assert.equal(blendSubtitle({ status: "active", memberCount: 2 }), "Blend · 2 people");
  assert.equal(blendSubtitle({ status: "pending", memberCount: 1 }), "Blend · Invite a friend");
});
