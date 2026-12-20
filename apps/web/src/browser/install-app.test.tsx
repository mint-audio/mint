import assert from "node:assert/strict";
import { test } from "node:test";
import { renderToStaticMarkup } from "react-dom/server";
import { InstallOffer } from "@/components/install-app";

test("the app is offered with this server's address, or the home screen tip when there is none", () => {
  const origin = "https://music.example";
  const offer = renderToStaticMarkup(<InstallOffer origin={origin} app={{ version: "1.0.0", build: 5, bytes: 61_400_000 }} />);
  assert.match(offer, /href="\/api\/app\/android"/);
  assert.match(offer, /1\.0\.0 · 61 MB/);
  assert.match(offer, />https:\/\/music\.example</);
  const local = renderToStaticMarkup(<InstallOffer origin="http://192.168.1.5:8080" app={{ version: "1.0.0", build: 5, bytes: 1 }} />);
  assert.match(local, /https:\/\/ address/);
  assert.doesNotMatch(local, />http:/);
  const none = renderToStaticMarkup(<InstallOffer origin={origin} app={null} />);
  assert.match(none, /Add to Home screen/);
  assert.doesNotMatch(none, /api\/app/);
});
