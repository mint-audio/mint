import assert from "node:assert/strict";
import { test } from "node:test";
import { importInvite } from "../src/spotify-import";
import { decodeSongFile, pastedImport, readMusicFiles, readSongLists } from "../src/song-list";

test("pasted lines become songs, whatever the numbering or dash", () => {
  assert.deepEqual(readSongLists("1. First Artist - One\n\n- Second, Third – Two - Live\nJust a title\r\nhttps://example.test/x"), [{ title: "Imported songs", songs: [
    { title: "One", artists: ["First Artist"] },
    { title: "Two - Live", artists: ["Second", "Third"] },
    { title: "Just a title", artists: [] },
  ] }]);
  assert.deepEqual(readSongLists(" \n "), []);
});

test("a lone link is sent as a link", () => {
  assert.deepEqual(pastedImport(" https://open.spotify.com/playlist/abc?si=1 \n"), { link: "https://open.spotify.com/playlist/abc?si=1" });
  assert.deepEqual(pastedImport("Artist - https"), { playlists: [{ title: "Imported songs", songs: [{ title: "https", artists: ["Artist"] }] }] });
});

test("an exported table keeps quotes, lengths and its file's name", () => {
  const csv = '﻿"Track URI","Track Name","Album Name","Artist Name(s)","Duration (ms)"\r\n"x","Say ""Hi"", now","Al\nbum","A;B","187906"\r\n"y","","","",""\r\n';
  assert.deepEqual(readSongLists(csv, "Road_trip.csv"), [{ title: "Road trip", songs: [
    { title: 'Say "Hi", now', artists: ["A", "B"], album: "Al\nbum", durationMs: 187906 }] }]);
  assert.equal(readSongLists(csv, "Liked_Songs.csv")[0]!.liked, true);
});

test("one file can hold several playlists", () => {
  const lists = readSongLists("Track name,Artist name,Playlist name,Time,ISRC\nOne,A,Morning,3:05,USABC1234567\nTwo,B,Evening,200,\nThree,C,Morning,,", "all.csv");
  assert.deepEqual(lists.map((item) => [item.title, item.songs.map((song) => [song.title, song.durationMs])]),
    [["Morning", [["One", 185000], ["Three", undefined]]], ["Evening", [["Two", 200000]]]]);
});

test("a file saved from Mint brings back likes and playlists, not the plays", () => {
  const csv = "\uFEFFPlaylist Name,Track Name,Artist Name(s),Album Name,Track Duration (ms),Played At\r\nLiked Songs,One,A,\"Al, the \"\"best\"\"\",60000,\r\nTrip,Two,B,,,\r\nListening history,One,A,Al,60000,2026-01-02T03:04:05Z\r\n";
  assert.deepEqual(readSongLists(csv, "mint-music.csv"), [
    { title: "Liked Songs", liked: true, songs: [{ title: "One", artists: ["A"], album: 'Al, the "best"', durationMs: 60000 }] },
    { title: "Trip", songs: [{ title: "Two", artists: ["B"] }] },
  ]);
});

test("the mark that keeps a spreadsheet from running a title goes away again", () => {
  const [found] = readSongLists("Playlist Name,Track Name,Artist Name(s)\n'=Mix,'+1,'@A\n'=Mix,''-x,'N Sync\n", "mint-music.csv");
  assert.deepEqual(found, { title: "=Mix", songs: [{ title: "+1", artists: ["@A"] }, { title: "'-x", artists: ["'N Sync"] }] });
});

test("Spotify's own data export and playlist files are understood", () => {
  const item = { track: { trackName: "One", artistName: "Earth, Wind & Fire", albumName: "Al" } };
  assert.deepEqual(readSongLists(JSON.stringify({ playlists: [{ name: "Mix", items: [item, { track: null }] }, { name: "Empty", items: [] }] })),
    [{ title: "Mix", songs: [{ title: "One", artists: ["Earth, Wind & Fire"], album: "Al" }] }]);
  assert.deepEqual(readSongLists(JSON.stringify({ tracks: [{ artist: "A", album: "B", track: "C" }] })),
    [{ title: "Liked Songs", liked: true, songs: [{ title: "C", artists: ["A"], album: "B" }] }]);
  assert.deepEqual(readSongLists("#EXTM3U\n#EXTINF:210,A - One\n/music/one.mp3", "Mix.m3u8"), [{ title: "Mix", songs: [{ title: "One", artists: ["A"] }] }]);
});

test("UTF-16 exports are decoded", () => {
  const text = "﻿Name\tArtist\tTime\nÉtoile\tA\t61";
  const bytes = new Uint8Array(Buffer.from(text, "utf16le"));
  assert.deepEqual(readSongLists(decodeSongFile(bytes), "Music.txt"), [{ title: "Music", songs: [{ title: "Étoile", artists: ["A"], durationMs: 61000 }] }]);
  assert.equal(decodeSongFile(new TextEncoder().encode("plain é")), "plain é");
});

test("Spotify's history files become plays, the most played song first and each play once", async () => {
  const file = (name: string, value: unknown) => ({ name, bytes: async () => new TextEncoder().encode(typeof value === "string" ? value : JSON.stringify(value)) });
  const heard = (ts: string, title: string | null, ms_played: number, more = {}) => ({ ts, ms_played, ip_addr: "x", master_metadata_track_name: title,
    master_metadata_album_artist_name: title && "A, B", master_metadata_album_album_name: title && "Al", ...more });
  const minute = Date.UTC(2023, 4, 1, 14, 3) / 60_000;
  const { playlists, history } = await readMusicFiles([
    file("StreamingHistory_music_0.json", [
      { endTime: "2023-05-01 14:03", artistName: "A, B", trackName: "Two", msPlayed: 200000 },
      { endTime: "2023-05-01 14:04", artistName: "C", trackName: "One", msPlayed: 31000 },
      { endTime: "2023-05-01 14:05", artistName: "C", trackName: "Passed over", msPlayed: 29000 },
    ]),
    file("Streaming_History_Audio_2023.json", [
      heard("2023-05-01T14:03:27Z", "Two", 200400), heard("2023-05-01T15:03:27Z", "two", 180000), heard("not a time", "Two", 180000),
      heard("2023-05-01T16:00:00Z", null, 900000), heard("2023-05-01T17:00:00Z", "Two", 200000, { incognito_mode: true }),
    ]),
    file("Mix.txt", "A - One"),
  ]);
  assert.deepEqual(playlists, [{ title: "Mix", songs: [{ title: "One", artists: ["A"] }] }]);
  assert.deepEqual(history, [
    { title: "Two", artists: ["A, B"], album: "Al", plays: [[minute, 200], [minute + 60, 180]] },
    { title: "One", artists: ["C"], plays: [[minute + 1, 31]] },
  ]);
  await assert.rejects(readMusicFiles([file("my_spotify_data.zip", "PK\u0003\u0004")]), /Unzip/);
  assert.deepEqual(await readMusicFiles([file("Empty.json", [])]), { playlists: [] });
});

test("an empty Home invites an import only where one is possible, then shows how far it is", () => {
  const imports = [{ status: "running" as const, counts: { imported: 3, failed: 1, pending: 6 } }];
  assert.equal(importInvite(undefined), null);
  assert.equal(importInvite({ imports: [] }), null);
  assert.equal(importInvite({ lists: true, imports: [] }), "Bring your playlists");
  assert.equal(importInvite({ lists: true, imports }), "Adding your music · 4 of 10");
});
