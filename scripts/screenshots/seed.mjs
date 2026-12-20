// Fills the scratch server for the pictures, only through its API: four members, the albums of music.json from the
// Free music plugin, likes, playlists, listening history and a Jam. Stops when a song's license isn't CC0, public
// domain or CC BY, and writes docs/screenshots/credits.json. Running it again on the same server adds nothing twice.
import { randomBytes, randomUUID } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const repo = join(here, "../..");
const origin = process.env.MINT_SHOTS_ORIGIN;
const statePath = process.env.MINT_SHOTS_STATE;
if (!origin || !statePath || !process.env.MINT_SHOTS_PASSWORD_FILE) throw new Error("Run this through scripts/screenshots/run.sh.");
const music = JSON.parse(readFileSync(join(here, "music.json"), "utf8"));
const state = existsSync(statePath) ? JSON.parse(readFileSync(statePath, "utf8")) : {};
const save = () => writeFileSync(statePath, JSON.stringify(state, null, 2), { mode: 0o600 });
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
const say = (line) => console.log(`    ${line}`);

/** One member's way into the API. Sign-ins are kept, because a Mint only allows so many in a while. */
class Member {
  constructor(cookie) { this.cookie = cookie; }
  static async signIn(email, password) {
    const kept = state.cookies?.[email];
    if (kept && (await fetch(`${origin}/api/browser-auth/session`, { headers: { cookie: kept } })).ok) return new Member(kept);
    const response = await fetch(`${origin}/api/browser-auth/login`, { method: "POST", headers: { origin, "content-type": "application/json" }, body: JSON.stringify({ email, password }) });
    if (response.status === 429) throw new Error("Too many sign-ins on the scratch server. Wait 15 minutes and run this again.");
    if (!response.ok) return null;
    const cookie = response.headers.get("set-cookie").split(";", 1)[0];
    state.cookies = { ...state.cookies, [email]: cookie };
    save();
    return new Member(cookie);
  }
  async call(method, path, body, { allow = [] } = {}) {
    for (let attempt = 0; ; attempt++) {
      const response = await fetch(`${origin}${path}`, {
        method, signal: AbortSignal.timeout(120_000),
        headers: { origin, cookie: this.cookie, ...(body === undefined ? {} : { "content-type": "application/json" }) },
        ...(body === undefined ? {} : { body: JSON.stringify(body) }),
      });
      const text = await response.text();
      if (response.status === 429 && attempt < 20) { await sleep(5000); continue; }
      if (!response.ok && !allow.includes(response.status)) throw new Error(`${method} ${path} answered ${response.status}: ${text.slice(0, 300)}`);
      try { return text ? JSON.parse(text) : {}; } catch { return { text }; }
    }
  }
}

// ----- the music --------------------------------------------------------------------------------------------------

/** Only licenses that let anybody show the music, also commercially, without asking. */
function fine(license) {
  const name = `${license?.name ?? ""} ${license?.url ?? ""}`;
  if (/\b(NC|SA|ND)\b|-nc|-sa|-nd|noncommercial|sharealike|noderiv/i.test(name)) return false;
  return /\bCC0\b|publicdomain|public domain|\bCC BY\b|licenses\/by\//i.test(name);
}
const sourceId = (link) => {
  const archive = /archive\.org\/details\/([^/?#]+)/.exec(link ?? "")?.[1];
  const open = /open\.audio\/library\/(?:albums|tracks)\/(\d+)/.exec(link ?? "")?.[1];
  return archive ? `ia:${archive}` : open ? `oa:${open}` : null;
};
const same = (a, b) => a.toLowerCase().replace(/[^a-z0-9]/g, "") === b.toLowerCase().replace(/[^a-z0-9]/g, "");

async function findAlbum(admin, wanted) {
  for (const words of [`${wanted.artist} ${wanted.title}`, wanted.title]) {
    const { results = [] } = await admin.call("GET", `/api/plugins/search?q=${encodeURIComponent(words)}&kind=album`);
    const row = results.find((row) => row.kind === "album" && sourceId(row.origin?.link) === wanted.source)
      ?? results.find((row) => row.kind === "album" && same(row.title, wanted.title) && same(row.artist, wanted.artist));
    if (row) return row;
  }
  throw new Error(`Free music has no album "${wanted.title}" by ${wanted.artist} (${wanted.source}).`);
}

const refuse = (title, license) => { throw new Error(`Stopped: "${title}" is under ${license?.name ?? "no license"}, not CC0, public domain or CC BY.`); };

/** Checks the license of the album and of each of its songs, and only then asks for them. */
async function addAlbum(admin, wanted) {
  const row = await findAlbum(admin, wanted), page = `/api/music/catalog/ytmusic/album/${row.provider_id}`;
  for (const { title, origin } of [row, ...(await admin.call("GET", page)).tracks]) if (!fine(origin?.license)) refuse(title, origin?.license);
  await admin.call("POST", "/api/music/acquisition/cobalt/album", { albumId: row.provider_id });
  const tracks = (await admin.call("GET", page)).tracks.filter((track) => track.library?.trackId).map(({ library, origin }) => ({ trackId: library.trackId, origin }));
  say(`${wanted.artist}, ${wanted.title}: ${tracks.length} songs (${row.origin.license.name})`);
  return { row, tracks };
}

async function waitForSongs(admin, ids) {
  const done = new Set(), failed = new Set();
  for (let round = 0; done.size + failed.size < ids.length; round++) {
    if (round > 360) throw new Error(`Only ${done.size} of ${ids.length} songs arrived in time.`);
    for (const id of ids.filter((id) => !done.has(id) && !failed.has(id))) {
      const status = await admin.call("GET", `/api/music/acquisition/cobalt/${id}`);
      if (["ready", "done", "complete", "completed", "available", "indexed"].includes(status.stage)) done.add(id);
      else if (status.error || ["failed", "error"].includes(status.stage)) failed.add(id);
    }
    if (done.size + failed.size < ids.length) await sleep(5000);
  }
  if (failed.size) say(`${failed.size} songs couldn't be downloaded and are left out`);
  return ids.filter((id) => done.has(id));
}

/** What the player knows about songs, the license among it. */
async function songsOf(admin, ids) {
  const items = [];
  for (let at = 0; at < ids.length; at += 100) items.push(...(await admin.call("POST", "/api/player/items", { ids: ids.slice(at, at + 100) })).items);
  return items.filter((item) => item.type === "track");
}

// ----- the people -------------------------------------------------------------------------------------------------

const people = [["Robin", "robin"], ["Sam", "sam"], ["Mika", "mika"], ["Noor", "noor"]];

async function member(admin, name, handle) {
  const email = `${handle}@example.test`;
  state.passwords ??= {};
  const password = state.passwords[handle] ??= randomBytes(12).toString("base64url");
  save();
  let signedIn = await Member.signIn(email, password);
  if (signedIn) return signedIn;
  const asked = await fetch(`${origin}/api/browser-auth/request-access`, {
    method: "POST", headers: { origin, "content-type": "application/json" },
    body: JSON.stringify({ name, email, password, confirm: password, note: "", website: "" }),
  });
  if (!asked.ok) throw new Error(`Asking for ${name}'s account answered ${asked.status}: ${(await asked.text()).slice(0, 200)}`);
  const { users = [] } = await admin.call("GET", "/api/admin/accounts?status=pending");
  const account = users.find((account) => account.email?.toLowerCase() === email);
  if (!account) throw new Error(`${name}'s account isn't waiting for approval.`);
  await admin.call("POST", `/api/admin/accounts/${account.id}/decision`, { approve: true });
  signedIn = await Member.signIn(email, password);
  if (!signedIn) throw new Error(`${name} can't sign in.`);
  say(`${name} has an account`);
  return signedIn;
}

// ----- all of it --------------------------------------------------------------------------------------------------

console.log("==> Filling the scratch server");
const admin = await Member.signIn(
  process.env.MINT_SHOTS_ADMIN || "admin@mint.local",
  readFileSync(process.env.MINT_SHOTS_PASSWORD_FILE, "utf8").trim(),
);
if (!admin) throw new Error("The admin can't sign in.");

// Free music is installed by the launcher after the first start; its search answers once it runs.
for (let round = 0; ; round++) {
  const { plugins = [] } = await admin.call("GET", "/api/admin/plugins");
  const free = plugins.find((plugin) => /free music/i.test(plugin.name ?? ""));
  const others = plugins.filter((plugin) => plugin !== free);
  if (others.length) throw new Error(`Only Free music may be installed, but there is also: ${others.map((plugin) => plugin.name).join(", ")}`);
  if (free && (await admin.call("GET", "/api/plugins/search?q=music&kind=album", undefined, { allow: [502, 503] })).results?.length) break;
  if (round > 120) throw new Error("Free music didn't start.");
  await sleep(5000);
}

const albums = [];
for (const wanted of music.albums) albums.push({ wanted, ...(await addAlbum(admin, wanted)) });
const ready = await waitForSongs(admin, albums.flatMap(({ tracks }) => tracks.map((track) => track.trackId)));
const songs = await songsOf(admin, ready);
const origins = new Map(albums.flatMap(({ tracks }) => tracks.map((track) => [track.trackId, track.origin])));
const credits = songs.map(({ id, title, artist, album }) => {
  const { license, link, credit } = origins.get(id) ?? {};
  if (!fine(license)) refuse(title, license);
  return { title, artist, album: album ?? null, license: license.name, licenseUrl: license.url ?? null, link: link ?? null, credit: credit ?? null };
});
const byAlbum = (title) => songs.filter((song) => same(song.album ?? "", title));

// In December a new Mint makes everybody's Wrapped, and the pictures should be the same all year.
await admin.call("POST", "/api/admin/wrapped/settings", { autoEnabled: false });
await admin.call("POST", "/api/admin/wrapped/run", { action: "reset" });

const members = {};
for (const [name, handle] of people) members[handle] = await member(admin, name, handle);
// Robin looks after this Mint, so the admin portal is shown under a made-up name.
const { users = [] } = await admin.call("GET", "/api/admin/accounts?status=active");
const robinAccount = users.find((account) => account.email === "robin@example.test");
if (robinAccount && robinAccount.role !== "admin") await admin.call("POST", `/api/admin/accounts/${robinAccount.id}/role`, { role: "admin" });

/** Songs of several albums in turn, so a playlist's cover is made of four. */
const mixed = (...titles) => { const lists = titles.map(byAlbum); return Array.from({ length: Math.max(...lists.map((list) => list.length)) }, (_, at) => lists.flatMap((list) => list[at] ?? [])).flat(); };
const everything = mixed(...music.albums.map(({ title }) => title));

if (!state.seeded) {
  const pick = (list, every) => list.filter((_, at) => at % every === 0);
  // Likes: everybody has their own taste.
  const likes = { robin: pick(everything, 3), sam: pick(everything, 4), mika: pick(everything, 5), noor: pick(everything, 2) };
  for (const [handle, list] of Object.entries(likes)) for (const song of list) await members[handle].call("PUT", `/api/music/likes/${song.id}`);
  // Playlists.
  const lists = [
    ["robin", "Sunday morning", mixed("Light Years", "Empty Orchestra", "Music from Neptune Flux", "The Shade from Our Trees").slice(0, 20)],
    ["robin", "Kitchen dancing", mixed("Duck On Cover", "It is time for Adventure", "The Beautiful Machine", "Fairytale").slice(0, 24)],
    ["robin", "Evening walk", mixed("Lost and Found", "Cylinders", "Addressed to the Stars", "Light Years").slice(0, 28)],
    ["sam", "Road trip", mixed("The Shade from Our Trees", "Duck On Cover", "The Beautiful Machine", "Lost and Found").slice(0, 18)],
  ];
  for (const [handle, title, list] of lists) await members[handle].call("POST", "/api/music/collections", { title, trackIds: list.map((song) => song.id) });
  // A few days of listening, the newest last.
  const day = 86_400_000;
  for (const [handle, member] of Object.entries(members)) {
    const heard = pick(everything, handle === "robin" ? 1 : 3).slice(0, 40);
    for (const [at, song] of heard.entries()) {
      const startedAt = new Date(Date.now() - (heard.length - at) * day / 6).toISOString();
      await member.call("POST", "/api/music/history", { eventId: randomUUID(), trackId: song.id, listenedMs: 60_000, completed: true, startedAt }, { allow: [400] });
    }
  }
  state.seeded = true;
  save();
}

// Albums Robin keeps.
for (const title of ["Duck On Cover", "It is time for Adventure", "Music from Neptune Flux"]) {
  const { row } = albums.find(({ wanted }) => wanted.title === title);
  await members.robin.call("PUT", `/api/music/albums/${row.provider_id}`, { title: row.title, artist: row.artist, artworkUrl: row.thumbnail_url });
}

// One new Jam, started by Sam, with Mika and Noor in it. Robin, who is in every other picture, stays out of it.
{
  const { jam: last } = await members.sam.call("GET", "/api/jams/current");
  if (last) await members.sam.call("POST", `/api/jams/${last.id}/end`, {});
  const jam = await members.sam.call("POST", "/api/jams", { name: "Friday night" });
  for (const handle of ["mika", "noor"]) await members[handle].call("POST", "/api/jams/join", { code: jam.code });
  const add = (handle, title, from, to) => members[handle].call("POST", `/api/jams/${jam.id}/queue`, { op: "add", trackIds: byAlbum(title).slice(from, to).map((song) => song.id) });
  await add("sam", "Lost and Found", 0, 2);
  await add("mika", "Fairytale", 0, 1);
  await add("noor", "The Shade from Our Trees", 0, 2);
  await add("mika", "Music from Neptune Flux", 0, 2);
  await add("sam", "Duck On Cover", 1, 2);
}

// The phone app's sign-in, for the pictures of the app.
if (!state.app || !(await fetch(`${origin}/api/browser-auth/session`, { headers: { authorization: `Bearer ${state.app.token}` } })).ok) {
  const answer = await fetch(`${origin}/api/app-auth/login`, { method: "POST", headers: { origin, "content-type": "application/json" }, body: JSON.stringify({ email: "robin@example.test", password: state.passwords.robin }) });
  if (!answer.ok) throw new Error(`Robin can't sign in to the app: ${answer.status}`);
  const { user, token, expiresAt } = await answer.json();
  state.app = { user, token, expiresAt, scope: randomUUID() };
}
state.members = Object.fromEntries(people.map(([, handle]) => [handle, `${handle}@example.test`]));
// Where their covers come from, so that the pictures never show one that isn't credited.
state.covers = albums.map(({ row }) => new URL(row.thumbnail_url, origin).searchParams.get("url"));
state.playlist = (await members.robin.call("GET", "/api/music/collections")).collections.find(({ title }) => title === "Evening walk").id;
state.albums = Object.fromEntries(albums.map(({ wanted, row }) => [wanted.title, row.provider_id]));
save();
const seen = new Set();
const unique = credits.filter((credit) => { const key = `${credit.artist}\n${credit.album}\n${credit.title}`; if (seen.has(key)) return false; seen.add(key); return true; })
  .sort((a, b) => `${a.artist} ${a.album} ${a.title}`.localeCompare(`${b.artist} ${b.album} ${b.title}`));
const about = "Music that can be seen or heard in these pictures, from Mint's Free music plugin. Every song is under CC0, in the public domain, or under CC BY, which asks you to name the artist.";
const credited = albums.map(({ wanted, row }) => ({ title: row.title, artist: row.artist, license: row.origin.license.name, licenseUrl: row.origin.license.url, link: row.origin.link ?? wanted.page }));
const write = (file, value) => { mkdirSync(join(repo, dirname(file)), { recursive: true }); writeFileSync(join(repo, file), `${JSON.stringify(value, null, 2)}\n`); };
write("docs/screenshots/credits.json", { about, albums: credited, songs: unique });
// The front page names them under its own pictures.
write("apps/web/public/landing/credits.json", { albums: credited });
say(`${songs.length} songs, ${unique.length} credited in docs/screenshots/credits.json`);
