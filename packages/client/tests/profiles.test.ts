import assert from "node:assert/strict";
import test from "node:test";
import { appLink, linkTarget, memberPath } from "../src/links";
import { aroundTitle, canShow, findPeopleApi, followersText, memberText, playlistKind, readFound, readPeople, readProfile } from "../src/profiles";

const id = "0f0e0d0c-0b0a-4908-8706-050403020100", person = { userId: id, name: "Ada", me: false, following: true, followers: 1 };

test("a link to a member opens their page in both apps", () => {
  for (const around of [undefined, "followers", "following"] as const) {
    const web = `https://mint.example${memberPath(id, around)}`, target = { host: "mint.example", kind: "member", id, ...(around ? { page: around } : {}) };
    assert.deepEqual([linkTarget(web), linkTarget(appLink(web))], [target, target]);
  }
  assert.equal(linkTarget("https://mint.example/app/people/ada"), null);
});

test("answers are read whole or not at all", () => {
  const profile = { ...person, follows: 2, since: 1, playlists: [], artists: [] };
  assert.deepEqual(readProfile(profile), profile);
  assert.equal(readProfile(person), null);
  assert.deepEqual(readPeople({ name: null, people: [person] }), { name: undefined, people: [person] });
  assert.deepEqual(readPeople("no"), { people: [] });
});

test("only fixed playlists of your own can be shown, and only where the server knows how", () => {
  const own = { role: "owner", rules: null, onProfile: false };
  assert.ok(canShow(own));
  for (const other of [{ ...own, role: "editor" }, { ...own, rules: { limit: 5 } }, { ...own, onProfile: undefined }]) assert.ok(!canShow(other));
  assert.deepEqual([playlistKind(own), playlistKind({ ...own, onProfile: true }), playlistKind({ ...own, role: "viewer" }), playlistKind({ ...own, rules: {} })], ["Private playlist", "Public playlist", "Playlist", "Smart playlist"]);
  assert.deepEqual([memberText({ ...person, playlists: 2 }), memberText(person), memberText({ ...person, me: true })], ["2 playlists · 1 follower", "1 follower", "You"]);
  assert.deepEqual(readFound({ people: [person] }), { people: [person], playlists: [] });
  assert.equal(findPeopleApi(" a "), "");
  assert.equal(findPeopleApi(" ad a "), "/api/people/find?q=ad%20a");
  assert.deepEqual([followersText(1), followersText(1200), aroundTitle("followers", "Ada"), aroundTitle("following")], ["1 follower", "1,200 followers", "Ada’s followers", "Following"]);
});
