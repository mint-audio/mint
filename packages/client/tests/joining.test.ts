import assert from "node:assert/strict";
import { test } from "node:test";
import { APPROVAL_CHECK_MS, appInviteLink, awaitApproval, inviteLink, readInvite } from "../src/joining";

const server = "https://music.example.com:8443", invite = "Ab_-".repeat(10) + "xyz";

test("both invite links lead back to the same server and invite", () => {
  assert.deepEqual(readInvite(inviteLink(server, invite)), { server, invite });
  assert.deepEqual(readInvite(appInviteLink(server, invite)), { server, invite });
  assert.deepEqual(readInvite(`Join my Mint: ${inviteLink(server, invite)} see you there`), { server, invite });
});

test("other text is not taken for an invite", () => {
  for (const text of ["", "music.example.com", `${server}/request-access`, inviteLink(server, "short"), inviteLink(server, `${invite}x`),
    `mint://join?server=%E0%A4%A&invite=${invite}`]) assert.equal(readInvite(text), null, text);
});

test("waiting signs in once approved, and stops when the password can never work", async (t) => {
  t.mock.timers.enable({ apis: ["setInterval", "Date"] });
  const refusal = (status: number) => Object.assign(new Error(`status ${status}`), { status });
  const answers: (Error | string)[] = [refusal(403), new TypeError("offline"), refusal(503), "session"];
  const heard: unknown[] = [];
  let tries = 0;
  const signIn = async () => { tries++; const next = answers.shift(); if (typeof next === "string") return next; throw next; };
  const listen = () => awaitApproval(signIn, (session) => heard.push(session), (message, final) => heard.push([message, final]));
  const settle = async (ms: number) => { t.mock.timers.tick(ms); for (let i = 0; i < 5; i++) await Promise.resolve(); };
  const waiting = listen();
  await settle(APPROVAL_CHECK_MS - 5000);
  assert.equal(tries, 0);
  for (let i = 0; i < 4; i++) await settle(APPROVAL_CHECK_MS);
  assert.deepEqual(heard, [["status 403", false], "session"]);
  await settle(APPROVAL_CHECK_MS * 2); await waiting.check();
  assert.equal(tries, 4);

  heard.length = 0; answers.push(refusal(429), refusal(401));
  const other = listen();
  await other.check(); await other.check(); await other.check();
  assert.deepEqual(heard, [["status 429", false], ["status 401", true]]);
});
