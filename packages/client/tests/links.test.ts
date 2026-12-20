import assert from "node:assert/strict";
import test from "node:test";
import { playlistJoinPath } from "../src/playlists";
import { albumPath, appLink, artistPath, linkTarget, songAlbumPath, songPath, stationLink } from "../src/links";

const id = "10000000-0000-4000-8000-000000000001", server = "https://Music.example.com:8443";
const read = (path: string) => linkTarget(appLink(server + path));
const host = "music.example.com:8443";

test("every shared link opens the same item in the phone app", () => {
  assert.deepEqual(read(songPath({ id, title: "A" })), { host, kind: "song", id });
  assert.deepEqual(read(albumPath("MPREb_x")), { host, kind: "album", id: "MPREb_x" });
  assert.deepEqual(read(albumPath("al_WyJhIl0")), { host, kind: "album", id: "al_WyJhIl0" });
  assert.deepEqual(read(artistPath("UCx")), { host, kind: "artist", id: "UCx" });
  assert.deepEqual(read(artistPath("ar_YQ")), { host, kind: "artist", id: "ar_YQ" });
  assert.deepEqual(read(`/app/collection/${id}`), { host, kind: "playlist", id });
  assert.deepEqual(read(playlistJoinPath("ABCD2345EFGH")), { host, kind: "sharedPlaylist", id: "ABCD2345EFGH" });
  assert.deepEqual(read(stationLink("top-100")), { host, kind: "station", id: "top-100" });
  assert.deepEqual(read("/app/jam/abc-def"), { host, kind: "jam", id: "ABCDEF" });
  assert.deepEqual(read("/app/blend/abc-def/"), { host, kind: "blendInvite", id: "ABCDEF" });
  assert.deepEqual(linkTarget(server + songAlbumPath({ id, title: "A&B", albumId: "al_x" })), { host, kind: "album", id: "al_x", song: id });
});

test("a song outside Mint opens its catalog album, or a search", () => {
  const song = { id: "", videoId: "abcdefghijk", title: "Tom & Jo", artist: "Duo" };
  assert.deepEqual(read(songPath({ ...song, albumId: "MPREb_x" })), { host, kind: "album", id: "MPREb_x", song: "abcdefghijk" });
  assert.deepEqual(read(songPath({ ...song, albumId: "al_x" })), { host, kind: "search", id: "Tom & Jo Duo" });
  assert.equal(songAlbumPath({ id, title: "A&B", albumId: "al_x" }), `/app/library/albums/al_x?type=track&q=A%26B&song=${id}`);
  assert.equal(songAlbumPath({ id, title: "A", album: "B", albumId: "al_x" }), `/app/library/albums/al_x?type=track&song=${id}`);
});

test("other addresses open nothing", () => {
  for (const link of ["mint://", "https://a.example/", "https://a.example/app", "javascript:alert(1)", "mint://a/app/collection/new",
    "mint://a/app/album/%E0%A4%A", "mint://a/app/song/x", "mint://a/app/manage?tab=jobs", "mint://a/app/search"]) assert.equal(linkTarget(link), null, link);
});
