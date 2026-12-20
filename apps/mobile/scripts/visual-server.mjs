// Loopback-only, disposable listener data. No private audio or access to a Mint installation.
import { readFileSync } from "node:fs";
import { createServer } from "node:http";
import { extname, join, normalize } from "node:path";
import { crc32, deflateSync } from "node:zlib";
import { drawing, featureAnswer } from "./visual-features.mjs";

const port = Number(process.env.MINT_VISUAL_PORT || 8099);
// Milliseconds before a song starts to arrive, to see how the player loads on a slow connection.
const slow = Number(process.env.MINT_VISUAL_SLOW || 0);
// An MP4 to offer as every song's music video, ready a moment after it is asked for.
const video = process.env.MINT_VISUAL_VIDEO ? readFileSync(process.env.MINT_VISUAL_VIDEO) : undefined;
// A folder with the built web app: then it is served here too, with the same fictional member signed in.
const web = process.env.MINT_VISUAL_WEB;
const types = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".png": "image/png", ".svg": "image/svg+xml", ".webp": "image/webp", ".woff2": "font/woff2", ".json": "application/json" };
const wanted = new Map();
const user = { id: "10000000-0000-4000-8000-000000000001", email: "demo@example.test", name: "Alex" };
const albums = [
  ["Blue Hour", "Night Ferry", "Tidal Glass", "Second Light", "Slow Motion"],
  ["Orange Air", "Iris Field", "Feverfew", "Wake Up Soft", "Gold Dust"],
  ["Violet Hills", "Pacific Signal", "Hidden Path", "Still Life", "Overgrown"],
  ["After Rain", "Quiet Company", "Arcade", "Half Light", "Moss"],
];
const cards = albums.map(([title, subtitle], i) => ({
  kind: "album", id: `al_${i}`, title, subtitle, imageUrl: `/api/artwork/${i}`,
}));
const tracks = albums.flatMap(([album, artist, ...songs], i) => songs.map((title, j) => ({
  id: `20000000-0000-4000-8000-0000000000${i}${j}`, title, artist, album, type: "track",
  thumb: cards[i].imageUrl, duration: 30000, albumId: cards[i].id, artistId: `ar_${i}`,
  stage: "ready", durationSec: 30, artworkUrl: cards[i].imageUrl,
})));
const likes = new Set([tracks[0].id, tracks[4].id, tracks[9].id]);

// Generate deterministic abstract covers with no remote image dependencies.
function chunk(name, data) {
  const out = Buffer.alloc(data.length + 12);
  out.writeUInt32BE(data.length);
  out.write(name, 4);
  data.copy(out, 8);
  out.writeUInt32BE(crc32(out.subarray(4, -4)), out.length - 4);
  return out;
}
function png({ width, height, pixels }) {
  const header = Buffer.alloc(13);
  header.writeUInt32BE(width);
  header.writeUInt32BE(height, 4);
  header[8] = 8;
  header[9] = 2;
  return Buffer.concat([Buffer.from("89504e470d0a1a0a", "hex"), chunk("IHDR", header), chunk("IDAT", deflateSync(pixels)), chunk("IEND", Buffer.alloc(0))]);
}
function art(index) {
  const size = 360;
  const pixels = Buffer.alloc(size * (size * 3 + 1));
  const palette = [[55, 160, 241], [250, 99, 32], [179, 80, 231], [22, 189, 118]][index];
  let offset = 0;
  for (let y = 0; y < size; y++) {
    offset++;
    for (let x = 0; x < size; x++) {
      const wave = Math.sin(x / 63 + index + y / 72);
      const sun = Math.hypot(x - 100 - index * 45, y - 118) < 66;
      const level = Math.floor((y + wave * 33) / 36);
      const shade = level >= 5 ? (10 - level) / 7 + 0.13 * wave : 0.45 + y / size;
      for (const channel of palette) pixels[offset++] = sun && level < 5 ? 248 : Math.max(0, Math.min(255, channel * shade + 12));
    }
  }
  return png({ width: size, height: size, pixels });
}
const person = (n, name) => ({ userId: `10000000-0000-4000-8000-00000000000${n}`, name });
const people = {
  me: { name: user.name, shareListening: false }, photos: {},
  invites: [{ id: "10000000-0000-4000-8000-000000000021", kind: "jam", title: "Friday night", code: "PREVIEWJ", from: person(2, "Robin") }],
  listening: [
    { ...person(3, "Sam"), track: { ...tracks[1], artworkUrl: tracks[1].artworkUrl ?? "/api/artwork/0", explicit: true }, jamCode: null },
    { ...person(2, "Robin"), track: { ...tracks[7], artworkUrl: tracks[7].artworkUrl ?? "/api/artwork/1", explicit: false }, jamCode: "PREVIEWJ" },
  ],
};
const covers = cards.map((_, i) => art(i)), drawn = new Map();
const wav = Buffer.alloc(44 + 16000 * 2 * 30);
wav.write("RIFF");
wav.writeUInt32LE(wav.length - 8, 4);
wav.write("WAVEfmt ", 8);
wav.writeUInt32LE(16, 16);
wav.writeUInt16LE(1, 20);
wav.writeUInt16LE(1, 22);
wav.writeUInt32LE(16000, 24);
wav.writeUInt32LE(32000, 28);
wav.writeUInt16LE(2, 32);
wav.writeUInt16LE(16, 34);
wav.write("data", 36);
wav.writeUInt32LE(wav.length - 44, 40);
for (let i = 0; i < 480000; i++) {
  const t = i / 16000;
  const note = [220, 330, 440, 277, 330, 494, 415, 330][Math.floor(t * 2) % 8];
  wav.writeInt16LE(Math.round(1700 * Math.sin(2 * Math.PI * note * t) * Math.sin(Math.PI * (t * 2 % 1))), 44 + i * 2);
}

createServer(async (req, res) => {
  const { pathname: path, searchParams: q } = new URL(req.url, "http://localhost");
  function json(value, status = 200) {
    res.writeHead(status, { "Content-Type": "application/json" });
    res.end(JSON.stringify(value));
  }
  if (path === "/api/app-auth/login" && req.method === "POST") {
    let body = "";
    for await (const buf of req) {
      body += buf;
      if (body.length > 2048) return json({}, 413);
    }
    let login;
    try { login = JSON.parse(body); } catch { return json({}, 400); }
    if (login.email !== user.email || login.password !== "demo") return json({ error: "Use the fictional preview login." }, 401);
    return json({ user, token: "ma_preview", expiresAt: new Date(Date.now() + 86400000).toISOString() });
  }
  if (path.startsWith("/api/artwork/")) {
    res.writeHead(200, { "Content-Type": "image/png" });
    return res.end(covers[Number(path.split("/").at(-1))] ?? covers[0]);
  }
  if (/^\/api\/plugins\/[^/]+\/picture$/.test(path)) {
    const name = q.get("url");
    if (!drawn.has(name)) drawn.set(name, png(drawing(name)));
    res.writeHead(200, { "Content-Type": "image/png", "Cache-Control": "max-age=600" });
    return res.end(drawn.get(name));
  }
  if (web && !path.startsWith("/api/")) {
    const file = extname(path) ? join(web, normalize(path)) : join(web, "index.html");
    try { const body = readFileSync(file); res.writeHead(200, { "Content-Type": types[extname(file)] ?? "application/octet-stream" }); return res.end(body); } catch { return json({}, 404); }
  }
  if (!web && req.headers.authorization !== "Bearer ma_preview") return json({ error: "Sign in again." }, 401);
  if (path.startsWith("/api/features/") || path === "/api/browser-auth/session") {
    let body = "";
    for await (const buf of req) body += buf;
    const { status = 200, ...answer } = await featureAnswer(path, req.method, q, body ? JSON.parse(body) : {}, tracks) ?? { status: 404, error: "Not part of the visual fixture." };
    return json(path === "/api/browser-auth/session" ? { user: { ...user, role: "admin", status: "active" }, sources: [], ...answer } : answer, status);
  }
  if (path === "/api/admin/plugins") return json({ plugins: [{ id: "30000000-0000-4000-8000-000000000001", key: "program:garden", feature: { id: "garden" }, name: "Song Garden", version: "1.0.0", description: "Every song you finish becomes a plant.", logo: null, host: null, private: false, program: true, resources: [], shelves: [], search: false, enabled: true, songs: 0, trouble: null, troubleAt: null }] });
  if (path === "/api/admin/accounts") return json({ accounts: [], pending: 0, total: 0 });
  if (path === "/api/player/session") return json({ memberId: user.id });
  if (path === "/api/browser-auth/logout" || path.endsWith("/rename") || path.endsWith("/disconnect")) return json({ ok: true });
  if (path === "/api/music/preferences") return json({ likes: [...likes], exclusions: [], privateSession: false });
  // As full as a busy listener's Home, so it is also the page to measure scrolling on.
  if (path === "/api/music/home") return json({ mixes: ["daily", "rediscover"], quickPicks: [...(process.env.MINT_VISUAL_FEATURES ? [{ kind: "liked", id: "liked", title: "Liked Songs", subtitle: "3 songs", imageUrl: null, href: "/app/collection?tab=likes" }] : []), ...cards, ...cards.slice(0, 2).map(t => ({ ...t, id: `${t.id}b` }))], shelves: [
    { id: "recent", title: "Back in rotation", kind: "songs", items: tracks.map(t => ({ ...t, trackId: t.id, imageUrl: t.thumb })) },
    { id: "artists", title: "Your artists", kind: "artists", items: cards.map((t, i) => ({ ...t, id: `ar_${i}`, title: t.subtitle, subtitle: "Artist", kind: "artist" })) },
    ...["Jump back in", "Recently added", "More like Night Ferry", "New releases", "Made for you", "From your library"].map((title, shelf) => ({
      id: `cards-${shelf}`, title, kind: "cards", items: Array.from({ length: 18 }, (_, i) => ({ ...cards[(i + shelf) % 4], id: `al_${(i + shelf) % 4}_${i}` })) })),
  ] });
  if (path === "/api/music/stations") return json({ stations: ["grid", "orbit", "sunburst", "waves", "hearts", "cassette"].map((pattern, i) => ({
    id: `station-${i}`, kind: "station", title: `Station ${i + 1}`, subtitle: "", description: "", category: "Genres", total: 20, saved: false, artworkUrl: null,
    cover: { pattern, paper: ["#1b1b3a", "#ff5c8a", "#3040a0", "#c2410c", "#7c1fa2", "#0f766e"][i], accent: "#ffb54a", ink: "#ffffff", title: `Station\n${i + 1}`, caption: "Genre" } })) });
  if (path === "/api/app") return json({ android: { version: "1.0.1", build: 99999999, bytes: 60000000 } });
  if (path === "/api/telemetry") {
    let body = "";
    for await (const buf of req) body += buf;
    for (const event of JSON.parse(body).events) if (event.type === "error") console.log(`[${event.kind}] ${event.title} (${event.where}) ${event.trail.join(" > ")}\n${event.stack}`);
    return json({ ok: true });
  }
  if (path === "/api/player/catalog") {
    const items = tracks.filter(t => (!q.has("id") || [t.albumId, t.artistId].includes(q.get("id"))) &&
      [t.title, t.artist, t.album].join(" ").toLowerCase().includes((q.get("q") ?? "").toLowerCase()));
    const type = q.get("type");
    if (type === "artist" || type === "album") {
      const list = [...new Map(items.map(t => [t[type], { ...t, id: t[`${type}Id`], type, title: t[type] }])).values()];
      return json({ items: list, total: list.length, start: 0 });
    }
    return json({ items, total: items.length, start: 0, title: items[0]?.[q.get("kind")] });
  }
  if (path.startsWith("/api/player/video/") && !path.endsWith("/file")) {
    if (video && req.method === "POST" && !wanted.has(path)) wanted.set(path, Date.now() + 2000);
    const at = wanted.get(path);
    return json({ state: !video ? "none" : !at ? "available" : Date.now() < at ? "preparing" : "ready" });
  }
  if (path.startsWith("/api/player/audio/") || (video && path.startsWith("/api/player/video/"))) {
    const media = path.startsWith("/api/player/video/") ? video : wav;
    if (slow) await new Promise(resolve => setTimeout(resolve, slow));
    const range = /^bytes=(\d+)-(\d*)$/.exec(req.headers.range ?? "");
    const start = Number(range?.[1] ?? 0);
    const end = Math.min(media.length - 1, Number(range?.[2] || media.length - 1));
    if (start > end) return json({}, 416);
    if (range) res.setHeader("Content-Range", `bytes ${start}-${end}/${media.length}`);
    res.writeHead(range ? 206 : 200, { "Accept-Ranges": "bytes", "Content-Type": media === wav ? "audio/wav" : "video/mp4", "Content-Length": end - start + 1 });
    return res.end(media.subarray(start, end + 1));
  }
  if (path.startsWith("/api/player/lyrics/")) {
    const at = seconds => `00:${seconds.toFixed(2).padStart(5, "0")}`;
    const words = ["Paper lanterns over the bay", "We hum along, the tide hums back", "Hold the note till morning light", "Let it go and sing again"];
    return json({ offsetMs: 0, source: "Preview", lyrics: { instrumental: false, plainLyrics: null, syncedLyrics: Array.from({ length: 7 }, (_, i) =>
      `[${at(i * 4)}]${words[i % 4].split(" ").map((word, j) => `<${at(i * 4 + j / 2)}>${word} `).join("")}`).join("\n") } });
  }
  if (path === "/api/music/collections") return json({ collections: [], folders: [], invitations: [] });
  if (path === "/api/music/artist-follows") return json({ artists: [] });
  if (path === "/api/music/albums") return json({ albums: cards.map(t => ({ ...t, artist: t.subtitle, artworkUrl: t.imageUrl })) });
  if (path === "/api/music/discover") return json({ items: tracks.map(item => ({ item, reason: "Preview mix" })), explanation: "Preview mix" });
  if (path === "/api/music/likes") return json({ tracks: tracks.filter(t => likes.has(t.id)), nextPage: null });
  if (path.startsWith("/api/music/likes/")) {
    const id = path.split("/").at(-1);
    if (req.method === "PUT") likes.add(id);
    if (req.method === "DELETE") likes.delete(id);
    return json({ ok: true });
  }
  if (path === "/api/music/history") return json({ entries: [], ok: true });
  if (path === "/api/music/catalog/search") return json({ results: [] });
  if (path.startsWith("/api/music/library/")) return json({ browseId: null });
  if (path === "/api/devices") return json({ id: "preview", token: "preview", devices: [] });
  if (path.endsWith("/poll")) return json({ command: null });
  if (path === "/api/people") return json(people);
  if (path.startsWith("/api/people/") && path.endsWith("/playing")) return json({ playing: { playing: true, time: 10, duration: 30,
    trackId: tracks[1].id, nextId: tracks[2].id, startedAt: null, reportedAt: Date.now() } });
  if (path === "/api/player/items") return json({ items: (await new Response(req).json()).ids.map(id => tracks.find(t => t.id === id)) });
  if (path === "/api/devices/clock") return json({ now: Date.now() });
  if (path === "/api/profile") {
    const { name = people.me.name, shareListening = people.me.shareListening } = await new Response(req).json();
    people.me = { name, shareListening };
    return json({ ok: true });
  }
  if (path === "/api/jams/current") return json({ jam: null });
  if (path === "/api/blends") return json({ blends: [] });
  if (path.startsWith("/api/player/analysis/")) return json({ result: null });
  if (path.startsWith("/api/player/lyrics/")) return json({ lyrics: { instrumental: true } });
  json({ error: "Not part of the visual fixture." }, 404);
}).listen(port, "127.0.0.1", () => console.log(`Mint preview API on http://127.0.0.1:${port}`));
