import assert from "node:assert/strict";
import { test } from "node:test";
import { pictureAgain, pictureUrl } from "../src/picture";

test("only the provider's pictures go through the server", () => {
  assert.equal(pictureUrl("https://lh3.googleusercontent.com/a=w120-h120?x=1&y"), "/api/image?url=https%3A%2F%2Flh3.googleusercontent.com%2Fa%3Dw120-h120%3Fx%3D1%26y");
  for (const url of ["/api/artwork/1", "", "https://example.com/a", "http://i.ytimg.com/a", "https://i.ytimg.com.example.com/a", "https://x@i.ytimg.com/a", "blob:1"]) assert.equal(pictureUrl(url), url);
});

test("a plugin's picture is tried again a few times, and others aren't", () => {
  const path = "/api/plugins/00000000-0000-4000-8000-000000000002/picture?u=a&s=b";
  assert.deepEqual([1, 2, 3, 4].map((failures) => pictureAgain(path, failures)), [2000, 8000, 30_000, null]);
  assert.equal(pictureAgain(`https://mint.example${path}`, 1), 2000);
  assert.equal(pictureAgain("/api/artwork/1", 1), null);
});
