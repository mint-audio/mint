import assert from "node:assert/strict";
import { afterEach, test } from "node:test";
import * as React from "react";
import { createElement, type ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { OriginDetails } from "@/components/app/song-origin";
import { PlaylistMatches } from "@/components/app/search-extras";
import { ToastProvider } from "@/components/ui/toast";
import { useMusicVideo } from "@/components/app/music-video";
import { ArtistView } from "./artist-page";
import { followItems } from "./catalog-artist-menu";
import { browserSession } from "./auth-api";
import { loadLibraryArtistLink, loadAlbum } from "./catalog-api";
import { findSongs, ofKind } from "./find-music";
import { HomeEmpty } from "./home";
import { brings, Linked, shelved } from "./plugins-admin";
import { canRadio, currentSources, setSources } from "@mint/client/plugins";

const user = { id: "00000000-0000-4000-8000-000000000001", name: "Ada", email: "ada@example.test", role: "user", status: "active" };
const free = { id: "00000000-0000-4000-8000-000000000002", name: "Free music", search: ["song", "playlist"], shelves: true };
const none = { catalog: null, downloads: null, videos: false, imports: false, plugins: [] };
const hash = "abcdefghij_-12345678", artistId = `UCplugin_${hash}`, albumId = `MPREplugin_${hash}`;
const origin = { from: "Free music", link: "https://music.example/1", license: { name: "CC BY 4.0", url: "https://creativecommons.org/licenses/by/4.0/" }, credit: null };
const song = { kind: "song", provider_id: "9qnqYL0eNNI", title: "One", artist: "Komi", duration_seconds: 61, artist_ids: [artistId], importable: true, origin };

function render(element: ReactElement) {
  const before = Object.getOwnPropertyDescriptor(globalThis, "React");
  Object.defineProperty(globalThis, "React", { value: React, configurable: true });
  try { return renderToStaticMarkup(createElement(ToastProvider, null, element)); }
  finally { if (before) Object.defineProperty(globalThis, "React", before); else Reflect.deleteProperty(globalThis, "React"); }
}
async function answering<T>(answers: (url: string) => unknown, run: (asked: string[]) => Promise<T>) {
  const real = globalThis.fetch, asked: string[] = [];
  globalThis.fetch = async (url) => { asked.push(String(url)); const body = answers(String(url)); return body ? Response.json(body) : new Response(null, { status: 503 }); };
  try { return await run(asked); } finally { globalThis.fetch = real; }
}
afterEach(() => setSources(null));

test("the session says where music comes from, and an older server keeps everything", async () => {
  assert.ok(currentSources().catalog && currentSources().imports);
  assert.equal((await browserSession(async () => Response.json({ user, sources: { ...none, imports: true, plugins: [free] } })))?.name, "Ada");
  assert.deepEqual([currentSources().catalog, currentSources().plugins[0]?.name], [null, "Free music"]);
  const same = currentSources();
  await browserSession(async () => Response.json({ user, sources: { ...none, imports: true, plugins: [free] } }));
  assert.equal(currentSources(), same, "nothing redraws every minute");
});

test("songs to add come from whoever searches", async () => {
  setSources({ sources: { ...none, plugins: [free] } });
  const found = await answering(() => ({ results: [song] }), async (asked) => {
    const songs = await findSongs("one", new AbortController().signal);
    assert.deepEqual(asked, ["/api/plugins/search?q=one&kind=song"], "nobody asks for a catalog that isn't there");
    return songs;
  });
  assert.deepEqual([found[0]?.videoId, found[0]?.importable, found[0]?.origin?.from], ["9qnqYL0eNNI", true, "Free music"]);
  setSources({ sources: none });
  await answering(() => null, async (asked) => {
    assert.deepEqual(await findSongs("one", new AbortController().signal), []);
    assert.equal(await loadLibraryArtistLink("Komi"), null);
    assert.deepEqual(asked, []);
  });
  setSources({ sources: { ...none, plugins: [free] } });
  await answering(() => null, () => assert.rejects(findSongs("one", new AbortController().signal)));
});

test("a plugin's playlist keeps its description and where each song is from", async () => {
  const body = { source: "ytmusic", browse_id: albumId, title: "Open air", artist: null, album_type: null, thumbnail_url: null, complete: true, description: "For picnics", origin: { ...origin, license: null },
    tracks: [{ title: "One", video_id: "9qnqYL0eNNI", importable: true, origin }] };
  const album = await loadAlbum(albumId, undefined, async () => Response.json(body));
  assert.deepEqual([album.description, album.origin?.from, album.tracks[0]?.origin?.license?.name], ["For picnics", "Free music", "CC BY 4.0"]);
  const row = { ...song, kind: "playlist" as const, provider_id: albumId, title: "Open air", artist: "", album: null, year: null, thumbnail_url: null, duration_seconds: null, artist_ids: [], explicit: false, library: null, importable: false, described_by: null, also: [] };
  assert.match(render(createElement(PlaylistMatches, { playlists: [], onOpen: () => undefined, found: ofKind([row], "playlist") })), /Open air.*Free music/);
});

test("details link the source and its licence", () => {
  const html = render(createElement(OriginDetails, { origin }));
  assert.match(html, /href="https:\/\/music\.example\/1"[^>]*>Free music/);
  assert.match(html, /License.*href="https:\/\/creativecommons\.org\/licenses\/by\/4\.0\/"[^>]*>CC BY 4\.0/);
});

test("nobody follows a plugin's artist, whose page says where it is from", () => {
  setSources({ sources: { ...none, plugins: [free] } });
  assert.deepEqual(followItems({ id: artistId, name: "Komi" }, () => undefined), []);
  assert.deepEqual([canRadio(artistId), canRadio("UCabcdefghijklmnopqrstuv"), canRadio(null)], [true, false, false]);
  const html = render(createElement(ArtistView, { library: null, allSongs: { songs: [] }, artist: { source: "ytmusic", browse_id: artistId, name: "Komi", thumbnail_url: null, items: [], complete: false, description: "Plays the piano.", origin } }));
  assert.doesNotMatch(html, /Follow/);
  assert.match(html, /About.*Plays the piano\..*Free music/);
});

test("without plugins an empty Home offers no search, and no song a video", () => {
  setSources({ sources: none });
  const html = render(createElement(HomeEmpty));
  assert.match(html, /No music here yet/);
  assert.doesNotMatch(html, /role="search"|YouTube/);
  const Video = () => createElement("p", null, String(useMusicVideo("song").offered));
  assert.match(render(createElement(Video)), /false/);
});

test("a program says what it brings like any other plugin", () => {
  assert.deepEqual(brings({ resources: ["catalog", "stream"], shelves: ["New"], search: true }), ["1 shelf on Home", "Search results", "Songs to play"]);
});

test("plugins stand on shelves by what they do, each once, and none gets lost", () => {
  const plugin = (name: string, resources: string[], feature: { id: string } | null = null) => ({ name, resources, feature }) as Parameters<typeof shelved>[0][number];
  const out = shelved([plugin("Mix", [], { id: "mix" }), plugin("Free music", ["catalog", "meta", "stream"]), plugin("Words", ["lyrics"]), plugin("DJ", [], { id: "dj" }), plugin("Archive", ["music"], { id: "archive" }), plugin("Odd", []), { ...plugin("Spotify", [], { id: "spotify" }), import: true }, { ...plugin("Bridge", []), link: { says: [] } }, { ...plugin("Radio", ["catalog"]), link: { says: [] } }]);
  assert.deepEqual(out.map(({ title, plugins }) => [title, plugins.map(({ name }) => name)]), [["Where music comes from", ["Archive", "Free music", "Radio"]], ["Bring what you have", ["Spotify"]], ["New things to do", ["DJ", "Mix"]], ["Lyrics and details", ["Words"]], ["Together with other apps", ["Bridge"]], ["Other", ["Odd"]]]);
});

test("an administrator reads what a plugin hears and does", () => {
  assert.match(render(createElement(Linked, { says: ["Hears when: somebody liked a song.", "Can: pause the music."] })), /Hears when: somebody liked a song\..*Can: pause the music\./);
  assert.doesNotMatch(render(createElement(Linked, { says: [] })), /<ul/);
});
