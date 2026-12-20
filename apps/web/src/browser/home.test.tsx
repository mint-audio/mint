import assert from "node:assert/strict";
import test from "node:test";
import * as React from "react";
import { createElement, type ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { ToastProvider } from "@/components/ui/toast";
import { HomeContent, HomeEmpty, HomeSkeleton, StarterArtists, tileCollection } from "./home";
import { loadHome, loadStarters, parseHome, safeHomeImage, shelfHref } from "./home-api";
import { ImportStore } from "./import-store";
import { ImportStoreContext } from "./imports";

const cover = "https://lh3.googleusercontent.com/cover=w544-h544";
const playlist = "11111111-1111-4111-8111-111111111111";
const track = "22222222-2222-4222-8222-222222222222";
const payload = {
  quickPicks: [
    { kind: "liked", id: "liked", title: "Liked Songs", subtitle: "12 songs", imageUrl: null, href: "/app/collection?tab=likes" },
    { kind: "album", id: "al_abc", title: "Fixture Album", subtitle: "Artist", imageUrl: "/api/artwork/al_abc", href: "/app/library/albums/al_abc?type=track" },
    { kind: "ytAlbum", id: "MPREb_fixture", title: "Catalog Album", subtitle: null, imageUrl: cover, href: "https://evil.example/app" },
    { kind: "ytArtist", id: "UCfixture", title: "Catalog Artist", subtitle: "Artist", imageUrl: "https://evil.example/x.jpg", href: "/app/artist/UCfixture" },
    { kind: "playlist", id: "not-a-uuid", title: "Broken", subtitle: null, imageUrl: null, href: "/app/collection/x" },
    { kind: "podcast", id: "x", title: "Unknown kind", subtitle: null, imageUrl: null, href: "/app" },
    { kind: "album", id: "al_abc", title: "Duplicate", subtitle: null, imageUrl: null, href: "/app" },
    { kind: "playlist", id: playlist, title: "Road Trip", imageUrl: "/api/artwork/../../etc/passwd", href: "/app//evil", extra: { ignored: true } },
  ],
  shelves: [
    { id: "recently-added", title: "Recently added", subtitle: null, kind: "cards", items: [
      { kind: "album", id: "al_new", title: "New Album", subtitle: "Artist", imageUrl: null, href: "/app/library/albums/al_new?type=track" },
      { kind: "album", id: "bad id", title: "Invalid", subtitle: null, imageUrl: null, href: "/app" },
    ] },
    { id: "top-artists", title: "Your top artists", subtitle: null, kind: "artists", items: [{ title: "No kind" }] },
    { id: "popular-UCfixture", title: "Popular from Catalog Artist", subtitle: null, kind: "songs", items: [
      { kind: "song", trackId: null, videoId: "Abcdefghi_1", title: "Catalog Song", artist: "Catalog Artist", album: null, imageUrl: cover,
        artistId: "UCfixture", albumId: null, importable: true, library: null, context: { artistId: "UCfixture" } },
      { kind: "song", trackId: track, videoId: null, title: "Library Song", artist: "Library Artist", album: "LP", imageUrl: null,
        artistId: null, albumId: null, importable: false, library: { trackId: track, stage: "ready", progress: 1 }, context: {} },
      { kind: "song", trackId: null, videoId: "bad", title: "No identity", artist: "", importable: true, context: null },
      { kind: "song", videoId: "Abcdefghi_2", artist: "Missing title" },
    ] },
    { id: "unknown-kind", title: "Odd", subtitle: null, kind: "carousel", items: [] },
    { id: "liked-recent", title: "Recently liked", subtitle: null, kind: "songs", items: [] },
  ],
  mixes: ["rediscover", "unknown", "daily"],
  future: "ignored",
};

test("home payload keeps valid tiles and drops invalid ones instead of failing", () => {
  const home = parseHome(payload);
  assert.deepEqual(home.quickPicks.map((tile) => tile.title), ["Liked Songs", "Fixture Album", "Catalog Album", "Catalog Artist", "Road Trip"]);
  const [, album, ytAlbum, ytArtist, road] = home.quickPicks;
  assert.equal(album?.imageUrl, "/api/artwork/al_abc");
  assert.equal(ytAlbum?.imageUrl, cover);
  assert.equal(ytAlbum?.href, "/app/album/MPREb_fixture", "off-site links fall back to the tile's own page");
  assert.equal(ytArtist?.imageUrl, null, "only allowlisted image hosts are kept");
  assert.equal(road?.imageUrl, null);
  assert.equal(road?.href, `/app/collection/${playlist}`);
  assert.deepEqual(home.mixes.map((mix) => mix.title), ["Daily mix", "Play it again"]);
  const albums = ["a", "b", "c", "d"].map((id) => `/api/artwork/${id}`);
  const cover4 = (artworkUrls: unknown) => parseHome({ ...payload, quickPicks: [{ kind: "playlist", id: playlist, title: "Mix", imageUrl: albums[0], artworkUrls }] }).quickPicks[0]?.artworkUrls;
  assert.deepEqual(cover4(albums), albums);
  assert.equal(cover4([...albums.slice(1), "https://evil.example/x.jpg"]), undefined, "a cover with an unsafe image falls back to one picture");
  assert.deepEqual(home.shelves.map((shelf) => shelf.id), ["recently-added", "popular-UCfixture"]);
  const songs = home.shelves[1]!;
  assert.equal(songs.kind, "songs");
  assert.equal(songs.items.length, 2);
  const [catalog, library] = songs.kind === "songs" ? songs.items : [];
  assert.deepEqual(catalog?.context, { artistId: "UCfixture" });
  assert.deepEqual(library?.context, { query: "Library Song Library Artist" });
  assert.equal(library?.importable, false);
  assert.throws(() => parseHome(null), /invalid response/);
  assert.deepEqual(parseHome({}), { quickPicks: [], mixes: [], shelves: [] });
});

test("home loads same-origin without caching", async () => {
  const calls: { url: string; init?: RequestInit }[] = [];
  const home = await loadHome(undefined, async (url, init) => { calls.push({ url: String(url), init }); return Response.json(payload); });
  assert.equal(home.quickPicks.length, 5);
  assert.equal(calls[0]?.url, "/api/music/home");
  assert.equal(calls[0]?.init?.credentials, "same-origin");
  assert.equal(calls[0]?.init?.cache, "no-store");
  await assert.rejects(loadHome(undefined, async () => new Response("nope", { status: 503 })), /Home couldn’t load/);
});

test("images, shelf destinations and tile playback map to safe app targets", () => {
  assert.equal(safeHomeImage("/api/artwork/abc?size=300"), "/api/artwork/abc?size=300");
  assert.equal(safeHomeImage("/api/other/abc"), null);
  assert.equal(safeHomeImage("javascript:alert(1)"), null);
  assert.equal(shelfHref("new-from-UCabc"), "/app/artist/UCabc");
  assert.equal(shelfHref("top-artists"), "/app/library?type=artist");
  assert.equal(shelfHref("jump-back-in"), "/app/settings?section=history");
  assert.equal(shelfHref("mystery"), null);
  assert.deepEqual(tileCollection({ kind: "liked", id: "liked" }), { kind: "native-liked", id: "" });
  assert.deepEqual(tileCollection({ kind: "album", id: "al_x" }), { kind: "album", id: "al_x" });
  assert.equal(tileCollection({ kind: "ytAlbum", id: "MPREb_x" }), null);
});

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

test("home renders quick picks, labelled shelves and shared song rows", () => {
  const html = render(createElement(HomeContent, { data: parseHome(payload) }));
  assert.match(html, /<h2 id="home-quick-picks" class="sr-only">Quick picks<\/h2>/);
  assert.match(html, /aria-label="Start listening"/, "large cards lead the page");
  for (const title of ["Liked Songs", "Fixture Album", "Catalog Album", "Road Trip", "New Album", "Daily mix", "Play it again", "Catalog Song", "Library Song"]) {
    assert.match(html, new RegExp(`aria-label="Play ${title}"`));
  }
  assert.doesNotMatch(html, /aria-label="Play Catalog Artist"/, "catalog artist tiles open the artist instead");
  assert.match(html, /<section aria-labelledby="shelf-recently-added"/);
  assert.match(html, /aria-label="Show all: Recently added"/);
  assert.match(html, /aria-label="Scroll Recently added right"/);
  assert.match(html, /aria-label="Add Catalog Song to library"/, "catalog songs use the shared SongRow");
  assert.doesNotMatch(html, /Recommendations and listening history/);
});

test("home loading and empty states", () => {
  const skeleton = render(createElement(HomeSkeleton));
  assert.match(skeleton, /aria-busy="true"/);
  assert.match(skeleton, /role="status"[^>]*>Loading your music…/);
  const empty = render(createElement(HomeEmpty));
  assert.match(empty, /Start by searching for an artist you love/);
  assert.match(empty, /role="search"/);
  assert.match(empty, /Browse your library/);
  assert.match(render(createElement(HomeEmpty, { saved: true })), /Your artists are saved/);
});

test("a new listener picks from safe artist tiles", async () => {
  const id = (letter: string) => `UC${letter.repeat(22)}`;
  const tile = (letter: string, kind = "ytArtist") => ({ kind, id: id(letter), title: `Artist ${letter}`, imageUrl: "https://evil.example/a.jpg", href: "/app" });
  const artists = await loadStarters(async () => Response.json({ artists: [tile("a"), tile("b"), tile("c", "liked"), { kind: "ytArtist" }] }));
  assert.deepEqual(artists.map((artist) => [artist.id, artist.imageUrl]), [[id("a"), null], [id("b"), null]]);
  await assert.rejects(loadStarters(async () => new Response(null, { status: 503 })));
  const show = (picked: string[]) => render(createElement(StarterArtists, { artists, picked, saving: false, onToggle() {}, onSave() {}, onSkip() {} }));
  assert.match(show([id("a")]), /aria-pressed="true"[^]*Artist a[^]*aria-pressed="false"[^]*Artist b/);
  assert.match(show([]), /<button[^>]*disabled=""[^>]*>\s*Done/);
  assert.match(show([]), />Skip</);
});
