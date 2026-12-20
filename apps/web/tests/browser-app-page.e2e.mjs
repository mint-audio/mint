// The kit of plugin pages in a real sealed frame: what Mint wants early waits for the page, forms work, and nothing of Mint's is in reach.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { createServer } from "node:http";
import { dirname, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { build } from "esbuild";

if (!process.env.MINT_E2E_PLAYWRIGHT) throw new Error("Set MINT_E2E_PLAYWRIGHT to a Playwright index.mjs.");
const { chromium } = await import(pathToFileURL(resolve(process.env.MINT_E2E_PLAYWRIGHT)).href);
const web = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const sandbox = /sandbox="([^"]+)"/.exec(await readFile(resolve(web, "src/browser/features/app-frames.tsx"), "utf8"))[1];
assert(!sandbox.includes("allow-same-origin"));
const plugin = `import { openMint } from ${JSON.stringify(resolve(web, "../../packages/client/src/plugin-kit.ts"))};
  let mint; const said = [], say = (...what) => { said.push(what.join(" ")); document.title = said.join("; "); };
  mint = await openMint({ go: ({ page }) => say("go", page, !!mint), tap: ({ action }) => say("tap", action, !!mint), act: (act) => say("act", act.do, !!mint), dj: () => { say("dj", !!mint); return { set: 1 }; } });
  mint.ready();
  for (const [name, reach] of Object.entries({ storage: () => localStorage.length, cookies: () => document.cookie, page: () => parent.document.title })) try { reach(); say("reached", name); } catch {}
  document.querySelector("form").addEventListener("submit", (event) => { event.preventDefault(); mint.toast({ text: new FormData(event.target).get("name") }); });`;
const script = (await build({ stdin: { contents: plugin, resolveDir: web, loader: "ts" }, bundle: true, write: false, format: "esm", target: "es2022" })).outputFiles[0].text;
const host = `<!doctype html><title>Mint</title><iframe sandbox="${sandbox}" src="/frame"></iframe><script>
  window.told = []; const frame = document.querySelector("iframe");
  frame.onload = () => { const { port1, port2 } = new MessageChannel(); port1.onmessage = ({ data }) => { told.push(data); if (data.ask) port1.postMessage({ n: data.n, is: true }); };
    frame.contentWindow.postMessage({ mint: 1 }, "*", [port2]);
    port1.postMessage({ tell: "hello", with: { look: { attributes: {}, sheets: [], styles: [], pictures: {} }, box: null, media: "", place: { page: "main" }, kept: {} } });
    port1.postMessage({ ask: "tap", n: 7, with: { action: "mix", about: { kind: "song" } } }); port1.postMessage({ tell: "act", with: { do: "play" } }); port1.postMessage({ ask: "dj", n: 8 }); };
</script>`;
const server = createServer((request, response) => {
  const [type, body] = request.url === "/frame" ? ["text/html", `<!doctype html><form><input name="name"><button>Save</button></form><script type="module">${script}</script>`] : ["text/html", host];
  response.writeHead(200, { "content-type": type }).end(body);
}).listen(0, "127.0.0.1");
await new Promise((done) => server.once("listening", done));
const browser = await chromium.launch({ headless: true, ...(process.env.MINT_E2E_CHROMIUM_PATH ? { executablePath: process.env.MINT_E2E_CHROMIUM_PATH } : {}) });
try {
  const page = await browser.newPage();
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  const inside = page.frames()[1] ?? await page.waitForEvent("frameattached");
  await inside.waitForFunction(() => document.title.includes("dj"));
  assert.equal(await inside.title(), "go main true; tap mix true; act play true; dj true");
  const told = () => page.evaluate(() => window.told);
  assert.deepEqual((await told()).filter(({ ask, n }) => !ask && n).map(({ n, is }) => [n, is]), [[7, true], [8, { set: 1 }]]);
  await inside.locator("input").fill("A new name");
  await inside.locator("button").click();
  await page.waitForFunction(() => window.told.some(({ ask }) => ask === "toast"));
  assert.deepEqual((await told()).find(({ ask }) => ask === "toast").with, { text: "A new name" });
  console.log("The kit waits for the page, forms work, and the frame is sealed.");
} finally { await browser.close(); server.close(); }
