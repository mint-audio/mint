import assert from "node:assert/strict";
import { test } from "node:test";
import { createAssistant, type Request } from "../src/assistant";
import { blocks, safeHref, spans } from "../src/markdown";

test("a message is followed until its answer is whole", async () => {
  const views = [
    { id: "c", messages: [{ kind: "you", text: "hi" }], ask: null, live: { revision: 2, text: "He", doing: "Thinking" } },
    { id: "c", messages: [{ kind: "you", text: "hi" }, { kind: "step", text: "Create a playlist" }, { kind: "mint", text: "Hello" }], ask: null, live: null },
  ];
  const asked: string[] = [];
  let changes = 0;
  const request = (async (path: string) => { asked.push(path); return path.endsWith("/messages") ? { chat: "c" } : views.shift(); }) as Request;
  const assistant = createAssistant(request, () => { changes++; });
  const seen: string[] = [];
  const done = new Promise<void>((resolve) => assistant.subscribe(() => { const { live, busy, messages } = assistant.get(); if (live) seen.push(live.text); if (!busy && messages.length === 3) resolve(); }));
  assert.equal(await assistant.say("  hi "), true);
  assert.equal(await assistant.say("again"), false);
  await done;
  assert.deepEqual(seen, ["He"]);
  assert.deepEqual(asked, ["/api/assistant/messages", "/api/assistant/chats/c", "/api/assistant/chats/c?seen=2"]);
  assert.equal(changes, 1);
  assistant.fresh();
  assert.deepEqual(assistant.get().messages, []);
});

test("a message that could not be sent is taken back", async () => {
  const assistant = createAssistant((async () => { throw new Error("That was the last message for today."); }) as Request);
  assert.equal(await assistant.say("hi"), false);
  assert.deepEqual([assistant.get().messages, assistant.get().busy, assistant.get().error], [[], false, "That was the last message for today."]);
});

test("markdown becomes data, and only harmless links are links", () => {
  assert.deepEqual(blocks("## Hi\n\n1. One\n2. **Two** `x`\n\ntext\nmore\n\n| a | b |\n| - | - |\n| c | d |\n").map(({ kind }) => kind), ["heading", "list", "text", "table"]);
  assert.deepEqual(spans("see [it](/support/x) and [bad](javascript:alert)"), [{ text: "see " }, { text: "it", href: "/support/x" }, { text: " and " }, { text: "bad" }]);
  for (const href of ["//evil.example", "/\\evil", "http://x", "data:x"]) assert.equal(safeHref(href), undefined);
});
