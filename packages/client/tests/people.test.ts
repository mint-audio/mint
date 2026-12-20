import assert from "node:assert/strict";
import test from "node:test";
import { createPeople, photoPath, type MemberInvite } from "../src/people.ts";

const id = (n: number) => `00000000-0000-4000-8000-${String(n).padStart(12, "0")}`;
const invite = (n: number, kind: MemberInvite["kind"] = "jam"): MemberInvite =>
  ({ id: id(n), kind, title: "Party", code: kind === "playlist" ? null : "ABCDEFGH", from: { userId: id(99), name: "Ada" } });

test("only invites that arrive later are news", async () => {
  let invites = [invite(1)];
  const people = createPeople(async () => ({ invites }));
  assert.deepEqual(await people.load(), []);
  invites = [invite(2), invite(1)];
  assert.deepEqual((await people.load()).map((item) => item.id), [id(2)]);
  assert.deepEqual(await people.load(), []);
  assert.equal(people.get()?.invites.length, 2);
});

test("a failed look keeps what was known, and an older server is asked once", async () => {
  let fail: Error | undefined, asked = 0;
  const people = createPeople(async () => { asked++; if (fail) throw fail; return { invites: [invite(1)] }; });
  await people.load();
  fail = new Error("offline");
  await people.load();
  assert.equal(people.get()?.invites.length, 1);
  fail = Object.assign(new Error("Not found"), { status: 404 });
  await people.load();
  await people.load();
  assert.equal(asked, 3);
});

test("an answer that was overtaken does not bring an invite back", async () => {
  const waiting: ((value: unknown) => void)[] = [];
  const people = createPeople(() => new Promise((resolve) => { waiting.push(resolve); }));
  const slow = people.load(), quick = people.load();
  waiting[1]!({ invites: [] });
  await quick;
  waiting[0]!({ invites: [invite(1)] });
  await slow;
  assert.deepEqual(people.get()?.invites, []);
});

test("each kind of invite is answered where it lives", async () => {
  const calls: unknown[] = [];
  const people = createPeople(async (...call) => { calls.push(call); return { invites: [] }; });
  await people.answer(invite(1, "playlist"), true);
  await people.answer(invite(2), false);
  assert.deepEqual(calls.filter((call) => (call as unknown[]).length > 1), [
    [`/api/music/collections/${id(1)}/invitation`, "POST", { accept: true }], [`/api/people/invites/${id(2)}`, "DELETE"]]);
});

test("a server without profiles still shows invites, and photos have one address", async () => {
  const people = createPeople(async () => ({ invites: [invite(1)] }));
  await people.load();
  const first = people.get();
  assert.deepEqual([first?.me, first?.listening, photoPath(first, id(5))], [null, [], null]);
  const newer = createPeople(async () => ({ invites: [], photos: { [id(5)]: id(6) }, me: { name: "Ada", shareListening: true } }));
  await newer.load();
  assert.equal(photoPath(newer.get(), id(5)), `/api/photos/${id(6)}`);
});
