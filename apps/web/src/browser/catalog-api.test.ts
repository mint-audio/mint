import assert from "node:assert/strict";
import test from "node:test";
import { loadLibraryAlbumLink, loadLibraryArtistLink, loadAlbum, loadArtist, requestCobaltAlbum,
  requestSong, safeThumbnailUrl, searchCatalog } from "./catalog-api";

const occurrence = "88888888-8888-4888-8888-888888888888";
function fake(response: unknown, calls: { url: string; init?: RequestInit }[]): typeof fetch {
  return async (url, init) => { calls.push({ url: String(url), init }); return Response.json(response); };
}

test("search is same-origin and explicitly scoped to one provider", async () => {
  const calls: { url: string; init?: RequestInit }[] = [];
  const result = await searchCatalog("beabadoobee", "ytmusic", "song", "us", undefined,
    fake({ source: "ytmusic", results: [{ key: "", provider_id: "abc", title: "Song", artist: "Artist", album: null }], has_more: false }, calls));
  assert.equal(result.results[0]?.provider_id, "abc");
  assert.equal(calls[0]?.url, "/api/music/catalog/search?q=beabadoobee&source=ytmusic&kind=song");
  assert.equal(calls[0]?.init?.credentials, "same-origin");
  assert.equal(calls[0]?.init?.redirect, "error");
  await assert.rejects(searchCatalog("x", "spotify", "album", "us", undefined, fake({}, calls)), /isn’t available there/);
  await assert.rejects(searchCatalog("x", "ytmusic", "song", "us", undefined,
    fake({ source: "spotify", results: [], has_more: false }, calls)), /invalid response/);
});

test("a mixed search labels artists and albums and passes a better spelling on", async () => {
  const calls: { url: string; init?: RequestInit }[] = [];
  const band = { key: "", kind: "artist", provider_id: "UC_fixture", title: "Band", artist: "", album: null };
  const record = { key: "", kind: "album", provider_id: "MPREb_fixture", title: "Record", artist: "Band", album: null };
  const result = await searchCatalog("bnad", "ytmusic", "mixed", "us", undefined,
    fake({ source: "ytmusic", results: [band, record], has_more: false, corrected: "band" }, calls));
  assert.deepEqual(result.results.map((item) => item.kind), ["artist", "album"]);
  assert.equal(result.corrected, "band");
  assert.equal(calls[0]?.url, "/api/music/catalog/search?q=bnad&source=ytmusic&kind=mixed");
  for (const bad of [{ ...band, kind: undefined }, { ...record, provider_id: "UC_fixture" }]) {
    await assert.rejects(searchCatalog("x", "ytmusic", "mixed", "us", undefined, fake({ source: "ytmusic", results: [bad], has_more: false }, calls)), /invalid response/);
  }
});

test("a catalog artist is selected only by its explicit browse ID", async () => {
  const calls: { url: string; init?: RequestInit }[] = [];
  const item = { source: "ytmusic", kind: "album", provider_id: "MPRE_fixture", title: "Record", artist: null, album: null };
  const details = await loadArtist("UC_fixture", undefined, fake({ source: "ytmusic", browse_id: "UC_fixture",
    name: "beabadoobee", complete: false, items: [item, item] }, calls));
  assert.equal(details.items.length, 2);
  assert.equal(calls[0]?.url, "/api/music/catalog/ytmusic/artist/UC_fixture");
  assert.equal(details.thumbnail_url, null);
  assert.equal(details.items[0]?.thumbnail_url, null);

  await assert.rejects(loadArtist("../secret", undefined, fake({}, calls)), /Invalid artist/);
  // A plugin's artist comes with all songs and albums at once.
  const all = Array.from({ length: 1000 }, (_, n) => ({ source: "ytmusic", kind: n < 500 ? "song" : "album", provider_id: `id_${n}`, title: "One", artist: "Ada", album: null }));
  const full = { source: "ytmusic", browse_id: "UCplugin_abcdefghij_-12345678", name: "Ada", complete: false, items: all };
  assert.equal((await loadArtist(full.browse_id, undefined, fake(full, []))).items.length, 1000);
  await assert.rejects(loadArtist("UC_fixture", undefined, fake({ source: "ytmusic", browse_id: "UC_other", name: "beabadoobee", complete: false, items: [] }, calls)), /verified/);
});

test("provider thumbnails are limited to fixed https image hosts", async () => {
  const calls: { url: string; init?: RequestInit }[] = [];
  const cover = "https://lh3.googleusercontent.com/cover=w544-h544-l90-rj";
  const result = await searchCatalog("beabadoobee", "ytmusic", "song", "us", undefined, fake({ source: "ytmusic", has_more: false, results: [
    { key: "", provider_id: "a", title: "A", artist: "", album: null, thumbnail_url: cover },
    { key: "", provider_id: "b", title: "B", artist: "", album: null, thumbnail_url: "https://evil.example/x.jpg" },
    { key: "", provider_id: "c", title: "C", artist: "", album: null, thumbnail_url: 7 },
  ] }, calls));
  assert.deepEqual(result.results.map((row) => row.thumbnail_url), [cover, null, null]);
  const artist = await loadArtist("UC_fixture", undefined, fake({ source: "ytmusic", browse_id: "UC_fixture", name: "beabadoobee",
    complete: false, thumbnail_url: "https://yt3.ggpht.com/face=w544-h544", items: [] }, calls));
  assert.equal(artist.thumbnail_url, "https://yt3.ggpht.com/face=w544-h544");
  for (const bad of ["http://i.ytimg.com/a", "https://user@i.ytimg.com/a", "https://i.ytimg.com:444/a",
    "https://i.ytimg.com.evil.example/a", "https://i.ytimg.com/a b", `https://i.ytimg.com/${"a".repeat(2048)}`]) {
    assert.equal(safeThumbnailUrl(bad), null, bad);
  }
  assert.equal(safeThumbnailUrl("https://i.ytimg.com/vi/x/hq.jpg"), "https://i.ytimg.com/vi/x/hq.jpg");
});

test("catalog albums are loaded by browse ID with per-track library state", async () => {
  const calls: { url: string; init?: RequestInit }[] = [];
  const loaded = await loadAlbum("MPREb_fixture", undefined, fake({
    source: "ytmusic", browse_id: "MPREb_fixture", title: "Album", artist: "Artist", artist_ids: ["UC_artist"], year: "2024",
    album_type: "Album", thumbnail_url: "https://lh3.googleusercontent.com/cover", complete: true,
    tracks: [{ position: 1, title: "One", video_id: "AAAAAAAAAAA", duration_seconds: 200, artist: "Artist", artist_ids: ["UC_artist"],
      thumbnail_url: null, importable: true, library: { trackId: occurrence, stage: "ready", progress: 1 } },
    { position: 2, title: "Two", video_id: null, duration_seconds: null, artist: "Artist", artist_ids: [], thumbnail_url: null,
      importable: false, library: null }],
  }, calls));
  assert.equal(calls[0]?.url, "/api/music/catalog/ytmusic/album/MPREb_fixture");
  assert.equal(loaded.tracks[0]?.library?.stage, "ready");
  assert.equal(loaded.tracks[1]?.importable, false);
  await assert.rejects(loadAlbum("UC_not_an_album", undefined, fake({}, calls)));
});

test("song and album imports send exactly one context", async () => {
  const calls: { url: string; init?: RequestInit }[] = [];
  const admitted = { trackId: occurrence, stage: "queued", needsQueue: false };
  await requestSong({ artistId: "UC_artist" }, "AAAAAAAAAAA", undefined, fake(admitted, calls));
  await requestSong({ albumId: "MPREb_fixture" }, "AAAAAAAAAAA", undefined, fake(admitted, calls));
  await requestSong({ query: "one" }, "AAAAAAAAAAA", undefined, fake(admitted, calls));
  assert.deepEqual(calls.map((call) => JSON.parse(String(call.init?.body))), [
    { artistId: "UC_artist", videoId: "AAAAAAAAAAA" }, { albumId: "MPREb_fixture", videoId: "AAAAAAAAAAA" },
    { query: "one", videoId: "AAAAAAAAAAA" },
  ]);
  const album = await requestCobaltAlbum("MPREb_fixture", undefined, fake({ albumId: "MPREb_fixture",
    tracks: [{ videoId: "AAAAAAAAAAA", trackId: occurrence, stage: "queued", error: null },
      { videoId: "BBBBBBBBBBB", trackId: null, stage: null, error: "Not verified." }] }, calls));
  assert.equal(calls.at(-1)?.url, "/api/music/acquisition/cobalt/album");
  assert.deepEqual(JSON.parse(String(calls.at(-1)?.init?.body)), { albumId: "MPREb_fixture" });
  assert.equal(album.tracks[1]?.error, "Not verified.");
});

test("library collections link to catalog pages only when the server matches them", async () => {
  const calls: { url: string; init?: RequestInit }[] = [];
  assert.equal(await loadLibraryArtistLink("Björk", undefined, fake({ browseId: "UC_artist" }, calls)), "UC_artist");
  assert.equal(await loadLibraryAlbumLink("A & B", "Album", undefined, fake({ browseId: null }, calls)), null);
  assert.equal(calls[0]?.url, "/api/music/library/artist-link?name=Bj%C3%B6rk");
  assert.equal(calls[1]?.url, "/api/music/library/album-link?artist=A+%26+B&album=Album");
});

test("catalog album search only accepts album browse IDs", async () => {
  const calls: { url: string; init?: RequestInit }[] = [];
  const hit = { key: "", provider_id: "MPREb_fixture1", title: "Album", artist: "Artist", album: null,
    thumbnail_url: "https://lh3.googleusercontent.com/cover" };
  const result = await searchCatalog("album", "ytmusic", "album", "us", undefined, fake({ source: "ytmusic", results: [hit], has_more: false }, calls));
  assert.equal(calls[0]?.url, "/api/music/catalog/search?q=album&source=ytmusic&kind=album");
  assert.equal(result.results[0]?.provider_id, "MPREb_fixture1");
  await assert.rejects(searchCatalog("album", "ytmusic", "album", "us", undefined,
    fake({ source: "ytmusic", results: [{ ...hit, provider_id: "UCnot_an_album" }], has_more: false }, calls)), /invalid response/);
});
