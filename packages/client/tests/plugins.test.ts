import assert from "node:assert/strict";
import { test } from "node:test";
import { bestOf, musicSources, onlyLibrary, originLines, originOf, pluginResults, pluginSearchPath, searchesBeyond, searchesText, searchOn, searchStart, silentText } from "../src/plugins";
import { trackInfoSchema } from "../src/music";
import { albumPath, artistPath } from "../src/links";

const origin = { from: "Free music", link: "https://music.example/1", license: { name: "CC BY 4.0", url: "https://creativecommons.org/licenses/by/4.0/" }, credit: null };
const hash = "abcdefghij_-12345678";
const row = (kind: string, provider_id: string, more = {}) => ({ kind, provider_id, title: "One", artist: "Ada", origin, ...more });

test("an origin never turns anything but a web address into a link", () => {
  assert.deepEqual(originOf(origin), origin);
  assert.deepEqual(originOf({ from: "Free music", link: "javascript:alert(1)", license: { name: "CC0", url: "data:x" } }),
    { from: "Free music", link: null, license: { name: "CC0", url: null }, credit: null });
  for (const none of [null, undefined, {}, { from: " " }, "x"]) assert.equal(originOf(none), null);
});

test("results that make no sense are left out", () => {
  const song = row("song", "9qnqYL0eNNI", { duration_seconds: 61, artist_ids: [`UCplugin_${hash}`, "UCx"], thumbnail_url: "https://elsewhere.example/a.jpg", importable: true });
  const found = pluginResults({ results: [song, row("album", `MPREplugin_${hash}`), row("playlist", `MPREplugin_${hash}`), row("artist", `UCplugin_${hash}`),
    row("artist", `MPREplugin_${hash}`), row("song", "../x"), { ...song, origin: null }, null], next: "more", failed: ["Slow", 1] });
  assert.deepEqual(found.results.map(({ kind }) => kind), ["song", "album", "playlist", "artist"]);
  assert.deepEqual(found.results[0]!.artist_ids, [`UCplugin_${hash}`]);
  assert.equal(found.results[0]!.thumbnail_url, null);
  assert.deepEqual([found.next, found.failed], ["more", ["Slow"]]);
  assert.deepEqual(pluginResults({ shelves: [] }), { results: [], failed: [] });
  assert.equal(pluginSearchPath("a & b", "song", "x="), "/api/plugins/search?q=a%20%26%20b&kind=song&page=x%3D");
});

test("a row that another source describes has that source's ids and pictures", () => {
  const also = [{ source: "program:cloudbox", name: "CloudBox", quality: { codec: "flac" } }];
  const described = { described_by: "Music", also, artist_ids: ["UCabc", `UCplugin_${hash}`, "../x"], thumbnail_url: "https://i.ytimg.com/vi/x/hq.jpg" };
  const found = pluginResults({ results: [row("song", "9qnqYL0eNNI", described), row("album", "MPREb_abc", described), row("artist", "UCabc", described),
    row("album", "MPREb_abc"), row("song", "9qnqYL0eNNI", { ...described, described_by: null })] });
  assert.deepEqual(found.results.map(({ kind, provider_id }) => `${kind} ${provider_id}`), ["song 9qnqYL0eNNI", "album MPREb_abc", "artist UCabc", "song 9qnqYL0eNNI"],
    "a catalog id only where the row says who describes it");
  assert.deepEqual(found.results[0]!.artist_ids, ["UCabc", `UCplugin_${hash}`]);
  assert.equal(found.results[0]!.thumbnail_url, "https://i.ytimg.com/vi/x/hq.jpg");
  assert.equal(found.results[0]!.also[0]!.name, "CloudBox");
  assert.deepEqual([found.results[3]!.thumbnail_url, found.results[3]!.artist_ids, found.results[3]!.described_by], [null, [`UCplugin_${hash}`], null]);
});

test("a plugin's pages are the catalog's", () => {
  assert.equal(albumPath(`MPREplugin_${hash}`), `/app/album/MPREplugin_${hash}`);
  assert.equal(artistPath(`UCplugin_${hash}`), `/app/artist/UCplugin_${hash}`);
});

test("apps hide what nobody offers, and nothing on an older server", () => {
  const old = musicSources({ user: {} });
  assert.ok(old.catalog && old.imports && searchesBeyond(old) && !onlyLibrary(old));
  const bare = musicSources({ sources: { catalog: null, downloads: null, videos: false, imports: false, plugins: [] } });
  assert.ok(onlyLibrary(bare) && !searchesBeyond(bare));
  const free = musicSources({ sources: { catalog: null, downloads: null, videos: false, imports: true,
    plugins: [{ id: "00000000-0000-4000-8000-000000000001", name: "Free music", search: ["song", "playlist"], shelves: true }] } });
  assert.deepEqual([searchesBeyond(free), searchesBeyond(free, "playlist"), searchesBeyond(free, "artist"), onlyLibrary(free)], [true, true, false, false]);
});

test("a song's details say where it came from", () => {
  const track = { id: "00000000-0000-4000-8000-000000000001", title: "One", artist: "Ada", album: null, year: null, source: null, codec: null, existingCodec: null, duration: 1,
    existingDuration: null, bytes: 1, createdAt: "", musicbrainzRecordingId: null, musicbrainzReleaseGroupId: null };
  assert.equal(trackInfoSchema.parse({ track }).track.origin, undefined);
  assert.deepEqual(trackInfoSchema.parse({ track: { ...track, origin } }).track.origin, origin);
  assert.equal(trackInfoSchema.parse({ track: { ...track, origin: 3 } }).track.origin, null);
});

test("a search for one kind goes on with everyone who answers it", async () => {
  const both = musicSources({ sources: { catalog: "Tunes", downloads: null, videos: false, imports: true,
    plugins: [{ id: "00000000-0000-4000-8000-000000000001", name: "Free music", search: ["song", "playlist"], shelves: true }] } });
  assert.deepEqual([searchStart(both, "song"), searchStart(both, "artist"), searchStart(both, "playlist")], [{ catalog: "", plugins: "" }, { catalog: "" }, { plugins: "" }]);
  const asked: string[] = [];
  const catalog = async (next?: string) => { asked.push(`catalog ${next}`); return next === "c2" ? { results: ["third"] } : next ? { results: ["second"], next: "c2" } : { results: [], next: "c1" }; };
  const own = pluginResults({ results: [row("song", "9qnqYL0eNNI")], failed: ["Slow"] });
  const first = await searchOn(searchStart(both, "song"), catalog, async () => { throw new Error(); });
  assert.deepEqual([first.catalog, first.plugins, first.failed, first.next], [["second"], [], true, { catalog: "c2", plugins: "" }]);
  const second = await searchOn(first.next!, catalog, async () => own);
  assert.deepEqual([second.catalog, second.plugins.length, second.failed, second.next, second.silent], [["third"], 1, false, undefined, ["Slow"]]);
  assert.deepEqual(asked, ["catalog undefined", "catalog c1", "catalog c2"]);
});

test("the best of both leaves room for either", () => {
  assert.deepEqual(bestOf([1, 2, 3, 4, 5, 6], [7, 8, 9], 4), [1, 2, 7, 8]);
  assert.deepEqual(bestOf([1], [7, 8, 9, 10], 4), [1, 7, 8, 9]);
  assert.deepEqual(bestOf([1, 2, 3, 4, 5], [], 4), [1, 2, 3, 4]);
});

test("details name the source, its licence and who went quiet", () => {
  assert.deepEqual(originLines(originOf(origin)!), [{ label: "Found in", text: "Free music", href: "https://music.example/1" },
    { label: "License", text: "CC BY 4.0", href: "https://creativecommons.org/licenses/by/4.0/" }]);
  assert.equal(searchesText(musicSources({ sources: { catalog: null, videos: false, imports: false } })), "Find songs, artists, albums and playlists in your library.");
  assert.equal(silentText([]), "");
  assert.equal(silentText(["One"]), "One didn’t answer.");
  assert.equal(silentText(["One", "Two", "Three"]), "One, Two and Three didn’t answer.");
});
