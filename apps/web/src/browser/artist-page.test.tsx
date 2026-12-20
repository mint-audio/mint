import assert from "node:assert/strict";
import test from "node:test";
import * as React from "react";
import { createElement, type ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { ToastProvider } from "@/components/ui/toast";
import { artistPlayerId } from "@/lib/player-protocol";
import { ArtistView, SONG_PAGE, loadLibraryArtist, matchesQuery, type LibraryArtist } from "./artist-page";
import { recallLoaded, rememberLoaded, useLoaded } from "./catalog-pages";
import { loadArtistReleases, loadArtistSongs, type YtArtist, type YtArtistItem } from "./catalog-api";
import { ImportStore } from "./import-store";
import { ImportStoreContext } from "./imports";
import type { SongRowSong } from "./song-row";
import { setFeatures } from "@mint/client/features";
import { keep } from "./features/load";

const ARTIST = "UCabcdefghijklmnopqrstuv";
const trackId = (n: number) => `00000000-0000-4000-8000-${String(n).padStart(12, "0")}`;
const videoId = (n: number) => `Vid${String(n).padStart(8, "0")}`;

function render(element: ReactElement) {
  const store = new ImportStore({ play: () => undefined, append: () => undefined, fetcher: async () => new Response(null, { status: 500 }) });
  const previousReact = Object.getOwnPropertyDescriptor(globalThis, "React");
  Object.defineProperty(globalThis, "React", { value: React, configurable: true });
  try {
    return renderToStaticMarkup(createElement(ToastProvider, null, createElement(ImportStoreContext.Provider, { value: store }, element)));
  } finally {
    if (previousReact) Object.defineProperty(globalThis, "React", previousReact);
    else Reflect.deleteProperty(globalThis, "React");
    store.dispose();
  }
}

const item = (patch: Partial<YtArtistItem>): YtArtistItem => ({ source: "ytmusic", kind: "song", provider_id: "x", title: "x", artist: "Fixture Artist",
  album: null, thumbnail_url: null, video_id: null, duration_seconds: null, artist_ids: [], music_video_type: null, importable: null,
  library: null, year: null, album_type: null, also: [], ...patch });
const song = (n: number): SongRowSong => ({ videoId: videoId(n), title: `Song ${n}`, importable: true, artist: "Fixture Artist",
  album: n % 2 ? "Odd Album" : "Even Album", thumbnail_url: null, duration_seconds: 180 });
const ytArtist: YtArtist = { source: "ytmusic", browse_id: ARTIST, name: "Fixture Artist", thumbnail_url: null, complete: false, items: [
  ...Array.from({ length: 5 }, (_, index) => item({ provider_id: videoId(index + 1), video_id: videoId(index + 1), title: `Song ${index + 1}`, importable: true })),
  item({ kind: "album", provider_id: "MPREb_album1", title: "Owned Record", year: "2024", album_type: "album" }),
  item({ kind: "album", provider_id: "MPREb_single", title: "New Single", year: "2026", album_type: "single" }),
  item({ kind: "artist", provider_id: "UCrelatedrelatedrelated1", title: "Related Artist" }),
] };
const library: LibraryArtist = { id: artistPlayerId("Fixture Artist"), name: "Fixture Artist", thumb: "/api/artwork/x?variant=artist", songTotal: 2,
  songs: [1, 2].map((n) => ({ id: trackId(n), type: "track" as const, title: `Library Song ${n}`, artist: "Fixture Artist", album: "Owned Record", duration: 1000 })),
  albums: [{ id: "al_owned", type: "album", title: "owned  record", artist: "Fixture Artist" }] };

function fake(responses: Record<string, unknown>, calls: string[]): typeof fetch {
  return async (url) => {
    const path = String(url);
    calls.push(path);
    const key = Object.keys(responses).find((prefix) => path.includes(prefix));
    return key ? Response.json(responses[key]) : Response.json({ error: "missing" }, { status: 404 });
  };
}

test("all songs load from the artist songs endpoint, keep only verified songs and match the artist", async () => {
  const calls: string[] = [];
  const body = { source: "ytmusic", browse_id: ARTIST, name: "Fixture Artist", songs_browse_id: "VLOLAK5uy_fixture1234", complete: true, songs: [
    item({ provider_id: videoId(1), video_id: videoId(1), title: "Song 1", importable: true }),
    item({ kind: "video", provider_id: videoId(2), video_id: videoId(2), title: "Video" }),
  ] };
  const result = await loadArtistSongs(ARTIST, undefined, fake({ "/songs": body }, calls));
  assert.equal(calls[0], `/api/music/catalog/ytmusic/artist/${ARTIST}/songs`);
  assert.deepEqual(result.songs.map((entry) => entry.title), ["Song 1"]);
  assert.equal(result.songs_browse_id, "VLOLAK5uy_fixture1234");
  await assert.rejects(loadArtistSongs("../x", undefined, fake({}, calls)), /Invalid artist/);
  await assert.rejects(loadArtistSongs(ARTIST, undefined, fake({ "/songs": { ...body, browse_id: "UCother" } }, calls)), /verified/);
  const odd = await loadArtistSongs(ARTIST, undefined, fake({ "/songs": { ...body, songs_browse_id: "VL../../x" } }, calls));
  assert.equal(odd.songs_browse_id, null);
});

test("library artists load their songs, albums and portrait from the library catalog", async () => {
  const calls: string[] = [];
  const id = artistPlayerId("Björk");
  const result = await loadLibraryArtist(id, new AbortController().signal, async (url) => {
    calls.push(String(url));
    const type = new URL(String(url), "http://mint.test").searchParams.get("type");
    const items = type === "artist" ? [{ id, type: "artist", title: "Björk", thumb: "/api/artwork/t?variant=artist" }]
      : type === "album" ? [{ id: "al_x", type: "album", title: "Debut" }] : [{ id: trackId(1), type: "track", title: "Human Behaviour" }];
    return Response.json({ items, total: type === "track" ? 3 : items.length, start: 0 });
  });
  assert.equal(result.name, "Björk");
  assert.equal(result.thumb, "/api/artwork/t?variant=artist");
  assert.equal(result.songTotal, 3);
  assert.deepEqual(result.albums.map((album) => album.title), ["Debut"]);
  assert.ok(calls.every((url) => url.startsWith("/api/player/catalog?") && url.includes(`id=${id}`) && url.includes("kind=artist")));
  await assert.rejects(loadLibraryArtist("al_x", new AbortController().signal, async () => Response.json({})), /isn’t valid/);
});

test("a library-only artist uses the artist layout with library songs and albums", () => {
  const html = render(createElement(ArtistView, { artist: null, library, allSongs: null }));
  assert.match(html, /class="artwork-page /);
  assert.match(html, /class="artist-hero/);
  assert.match(html, /<h1[^>]*>Fixture Artist<\/h1>/);
  assert.match(html, /In your library · 2 songs/);
  assert.match(html, /aria-label="Play Fixture Artist"/);
  assert.match(html, /aria-label="Shuffle Fixture Artist"/);
  assert.match(html, /Library Song 1/);
  assert.match(html, />owned  record<\/span>/);
  assert.doesNotMatch(html, /Popular|Fans also like|Albums &amp; singles/);
});

test("a linked artist shows popular, the library copy, every song in chunks, releases and related artists", () => {
  const all = Array.from({ length: 120 }, (_, index) => song(index + 1));
  const html = render(createElement(ArtistView, { artist: ytArtist, library, allSongs: { songs: all } }));
  assert.match(html, /class="artwork-page /);
  const order = ["Popular", "In your library", "All songs", "Albums &amp; singles", "Fans also like"].map((title) => html.indexOf(`>${title}</h2>`));
  assert.ok(order.every((index, position) => index > 0 && (position === 0 || index > order[position - 1]!)), String(order));
  assert.match(html, /href="#section-in-your-library"/);
  const allSongs = html.slice(html.indexOf(">All songs</h2>"), html.indexOf(">Albums &amp; singles</h2>"));
  assert.equal(allSongs.match(/<li /g)?.length, SONG_PAGE);
  assert.match(allSongs, /Show more/);
  assert.match(allSongs, /Showing 50 of 120 songs/);
  assert.match(allSongs, /aria-label="Search in artist"|placeholder="Search in artist"/);
  assert.match(html, /aria-pressed="true"[^>]*>All</);
  assert.match(html, />Singles &amp; EPs</);
  assert.match(html, /Single · 2026/);
  assert.match(html, /Owned Record<\/span><span[^>]*>Album · 2024<span class="sr-only">, in your library/);
  assert.match(html, />Related Artist<\/span>/);
});

test("what a plugin knows about an artist stands above the related artists, and without any there is no gap", () => {
  const concerts = { id: "concerts", name: "Concerts", on: true, artist: true, pages: [] };
  const linked = () => render(createElement(ArtistView, { artist: ytArtist, library, allSongs: { songs: [song(1)] } }));
  try {
    setFeatures({ features: [concerts] });
    assert.doesNotMatch(linked(), /aria-label="Concerts"/, "nothing while it loads");
    keep("artist:concerts:Fixture Artist", { blocks: [{ kind: "heading", title: "Upcoming concerts" }, { kind: "rows", rows: [{ title: "Oslo", tone: "plain", tap: { do: "web", url: "https://tickets.example/1" } }] }] });
    const html = linked(), at = html.indexOf(">Upcoming concerts</h2>");
    assert.ok(at > html.indexOf(">Albums &amp; singles</h2>") && at < html.indexOf(">Fans also like</h2>") && html.includes("Oslo"));
    assert.match(render(createElement(ArtistView, { artist: null, library, allSongs: null })), /Upcoming concerts/);
    keep("artist:concerts:Fixture Artist", { blocks: [] });
    assert.doesNotMatch(linked(), /aria-label="Concerts"/);
    setFeatures({ features: [{ ...concerts, on: false }] });
    keep("artist:concerts:Fixture Artist", { blocks: [{ kind: "heading", title: "Upcoming concerts" }] });
    assert.doesNotMatch(linked(), /Upcoming concerts/);
  } finally { setFeatures({}); }
});

test("all songs show a loading state and a retryable error", () => {
  assert.match(render(createElement(ArtistView, { artist: ytArtist, library: null, allSongs: null })), /Loading all songs…/);
  const failed = render(createElement(ArtistView, { artist: ytArtist, library: null, allSongs: { error: "Songs failed." }, onRetrySongs: () => undefined }));
  assert.match(failed, /role="alert"[^>]*><p[^>]*>Songs failed\.<\/p><button[^>]*>Try again/);
  assert.doesNotMatch(failed, /In your library/);
});

test("a full row of releases offers the whole list, which loads from its own endpoint", async () => {
  const rows = Array.from({ length: 10 }, (_, n) => item({ kind: "album", provider_id: `MPREb_${n}`, title: `Single ${n}`, year: "2024", album_type: "single" }));
  const page = (items: YtArtistItem[]) => render(createElement(ArtistView, { artist: { ...ytArtist, items }, library: null, allSongs: { songs: [] } }));
  assert.match(page(rows), /<button[^>]*>See all<\/button>/);
  assert.doesNotMatch(page(rows.slice(1)), />See all</);
  const calls: string[] = [];
  const body = { source: "ytmusic", browse_id: ARTIST, name: "Fixture Artist", complete: true, items: rows };
  assert.equal((await loadArtistReleases(ARTIST, undefined, fake({ "/releases": body }, calls))).items.length, 10);
  assert.equal(calls[0], `/api/music/catalog/ytmusic/artist/${ARTIST}/releases`);
  await assert.rejects(loadArtistReleases(ARTIST, undefined, fake({ "/releases": { ...body, browse_id: "UCother" } }, calls)), /verified/);
});

test("the in-artist filter matches every word across title and album", () => {
  assert.ok(matchesQuery("", "anything"));
  assert.ok(matchesQuery("odd  song", "Song 1", "Odd Album"));
  assert.ok(matchesQuery("ÉTÉ", "été"));
  assert.ok(!matchesQuery("odd even", "Song 1", "Odd Album"));
});

test("reopened catalog pages render the remembered result at once and expire it", () => {
  const load = async (id: string) => `loaded ${id}`;
  function Page({ id }: { id: string }) {
    const loaded = useLoaded<string>(id, load, 0);
    return createElement("p", null, loaded?.value ?? "loading");
  }
  assert.match(render(createElement(Page, { id: "a" })), /^<p>loading<\/p>/);
  rememberLoaded(load, "a", "remembered a");
  assert.match(render(createElement(Page, { id: "a" })), /^<p>remembered a<\/p>/);
  assert.match(render(createElement(Page, { id: "b" })), /^<p>loading<\/p>/);
  assert.equal(recallLoaded(load, "a", Date.now() + 11 * 60_000), null);
  for (let index = 0; index < 30; index += 1) rememberLoaded(load, `x${index}`, "x");
  assert.equal(recallLoaded(load, "a"), null, "oldest entries are dropped past the bound");
  assert.deepEqual(recallLoaded(load, "x29"), { value: "x" });
});
