/** Song lists for an import without any account: pasted text, or a file another music service exported. */

export type ListedSong = { title: string; artists: string[]; album?: string; durationMs?: number; isrc?: string };
export type SongList = { title: string; liked?: boolean; songs: ListedSong[] };
/** When a play ended, in minutes since 1970, and how many seconds were heard. */
export type Play = [minute: number, seconds: number];
export type PlayedSong = ListedSong & { plays: Play[] };
/** What to send for chosen files. Servers that don't know `history` ignore it. */
export type FileImport = { playlists: SongList[]; history?: PlayedSong[] };

/** Mint downloads or looks up no more songs of a history than this. */
const MAX_PLAYED = 2000;
/** Services count a play from here. */
const HEARD_MS = 30_000;

const COLUMNS = {
  title: ["track name", "name", "title", "song", "track", "song name", "song title", "track title"],
  artist: ["artist name(s)", "artist name", "artist names", "artist(s)", "artist", "artists", "track artist"],
  album: ["album name", "album", "album title"],
  ms: ["track duration (ms)", "duration (ms)", "duration_ms", "duration ms"],
  length: ["duration", "time", "length"],
  isrc: ["isrc", "track isrc"],
  playlist: ["playlist name", "playlist"],
  played: ["played at"],
} as const;

const LIKED = /^(?:your )?(?:liked|favou?rite|saved)[ _-]?(?:songs|tracks)$|^likes$/i;
const list = (title: string, songs: ListedSong[]): SongList => ({ title, ...(LIKED.test(title) ? { liked: true } : {}), songs });
const names = (value: string) => value.split(/[;,]/).map((name) => name.trim()).filter(Boolean).slice(0, 16);

/** Rows of a delimited file; quoted cells may hold delimiters, quotes and line breaks. */
function rows(text: string, delimiter: string) {
  const all: string[][] = [];
  let row: string[] = [], cell = "", quoted = false;
  for (let i = 0; i < text.length; i++) {
    const char = text[i]!;
    if (quoted) {
      if (char !== '"') cell += char;
      else if (text[i + 1] === '"') { cell += char; i++; }
      else quoted = false;
    } else if (char === '"' && !cell.trim()) { quoted = true; cell = ""; }
    else if (char === delimiter) { row.push(cell); cell = ""; }
    else if (char === "\n" || char === "\r") {
      if (char === "\r" && text[i + 1] === "\n") i++;
      row.push(cell); all.push(row); row = []; cell = "";
    } else cell += char;
  }
  if (cell || row.length) { row.push(cell); all.push(row); }
  return all;
}

function milliseconds(value: string) {
  const parts = value.trim().split(":").map(Number);
  if (!value.trim() || parts.length > 3 || parts.some((part) => !Number.isFinite(part))) return undefined;
  const seconds = parts.reduce((sum, part) => sum * 60 + part, 0);
  // A bare number is seconds, unless no song could be that long.
  return Math.round(seconds > 10_000 ? seconds : seconds * 1000) || undefined;
}

/** A table with a header row naming at least a song and an artist column, in any order. */
function table(text: string, title: string): SongList[] | null {
  const head = text.slice(0, text.search(/[\r\n]|$/));
  const delimiter = ["\t", ";", ","].find((mark) => head.includes(mark));
  if (!delimiter) return null;
  const header = rows(head, delimiter)[0]!.map((cell) => cell.trim().toLowerCase());
  const at = (column: keyof typeof COLUMNS) => {
    for (const name of COLUMNS[column]) if (header.includes(name)) return header.indexOf(name);
    return -1;
  };
  const column = { title: at("title"), artist: at("artist"), album: at("album"), ms: at("ms"), length: at("length"), isrc: at("isrc"), playlist: at("playlist"), played: at("played") };
  if (column.title < 0 || column.artist < 0) return null;
  const lists = new Map<string, ListedSong[]>();
  for (const row of rows(text, delimiter).slice(1)) {
    // Mint's own file marks text that a spreadsheet would run as a formula with a quote.
    const cell = (index: number) => (index < 0 ? "" : row[index] ?? "").trim().replace(/^'(?='*[=+@-])/, "");
    // A play in Mint's own file is history, not a song on a list.
    if (!cell(column.title) || cell(column.played)) continue;
    const name = cell(column.playlist) || title;
    const durationMs = Math.round(Number(cell(column.ms))) || milliseconds(cell(column.length));
    const song: ListedSong = { title: cell(column.title), artists: names(cell(column.artist)),
      ...(cell(column.album) ? { album: cell(column.album) } : {}), ...(durationMs ? { durationMs } : {}), ...(cell(column.isrc) ? { isrc: cell(column.isrc) } : {}) };
    const songs = lists.get(name);
    if (songs) songs.push(song); else lists.set(name, [song]);
  }
  return [...lists].map(([name, songs]) => list(name, songs));
}

/** The files Spotify sends when someone asks for their own data: `Playlist1.json` and `YourLibrary.json`. */
function accountData(text: string): SongList[] | null {
  let data: unknown;
  try { data = JSON.parse(text); } catch { return null; }
  const record = (value: unknown) => (value && typeof value === "object" ? value : {}) as Record<string, unknown>;
  const each = (value: unknown) => Array.isArray(value) ? value.map(record) : [];
  const string = (value: unknown) => typeof value === "string" ? value : "";
  const song = (title: unknown, artist: unknown, album: unknown): ListedSong[] => string(title).trim()
    ? [{ title: string(title), artists: string(artist).trim() ? [string(artist)] : [], ...(string(album) ? { album: string(album) } : {}) }] : [];
  const root = record(data);
  const playlists = each(root.playlists).map((playlist) => list(string(playlist.name) || "Playlist", each(playlist.items).flatMap((item) => {
    const track = record(item.track);
    return song(track.trackName, track.artistName, track.albumName);
  })));
  const liked = each(root.tracks).flatMap((track) => song(track.track, track.artist, track.album));
  return liked.length ? [...playlists, { title: "Liked Songs", liked: true, songs: liked }] : playlists;
}

/**
 * Collects the plays in Spotify's listening history: `StreamingHistory_music_0.json` from the quick download, or
 * `Streaming_History_Audio_2020_1.json` from the full one. Only the song, time and length are read. False for any other file.
 */
function addPlays(text: string, songs: Map<string, { song: ListedSong; plays: Map<number, number> }>) {
  if (!/^\[\s*\{/.test(text) || !/"(?:msPlayed|ms_played)"/.test(text.slice(0, 5000))) return false;
  let rows: unknown;
  try { rows = JSON.parse(text); } catch { throw new Error("That file is damaged. Download it again."); }
  for (const row of rows as Record<string, unknown>[]) {
    const title = row?.trackName ?? row?.master_metadata_track_name, artist = row?.artistName ?? row?.master_metadata_album_artist_name;
    const album = row?.master_metadata_album_album_name, length = Number(row?.msPlayed ?? row?.ms_played);
    if (typeof title !== "string" || typeof artist !== "string" || !title.trim() || !artist.trim() || !(length >= HEARD_MS) || row.incognito_mode === true) continue;
    // "2023-05-01 14:03" is in UTC, like "2023-05-01T14:03:27Z".
    const minute = Math.floor(Date.parse(typeof row.endTime === "string" ? `${row.endTime.trim().replace(" ", "T")}Z` : String(row.ts)) / 60_000);
    if (!Number.isFinite(minute)) continue;
    const key = `${title}\n${artist}`.toLowerCase();
    let found = songs.get(key);
    if (!found) songs.set(key, found = { song: { title, artists: [artist] }, plays: new Map() });
    if (typeof album === "string" && album) found.song.album ??= album;
    // Both downloads together hold the same plays twice.
    found.plays.set(minute, Math.max(found.plays.get(minute) ?? 0, Math.round(length / 1000)));
  }
  return true;
}

/** Reads chosen files one after another, so only one is in memory at a time. */
export async function readMusicFiles(files: { name: string; bytes(): Promise<Uint8Array> }[]): Promise<FileImport> {
  const playlists: SongList[] = [], songs: Parameters<typeof addPlays>[1] = new Map();
  for (const file of files) {
    const bytes = await file.bytes();
    if (bytes[0] === 0x50 && bytes[1] === 0x4b && bytes[2] === 3) throw new Error("Unzip that file first, then choose the files inside it.");
    const text = decodeSongFile(bytes);
    if (!addPlays(text.replace(/^\uFEFF/, "").trim(), songs)) playlists.push(...readSongLists(text, file.name));
  }
  const history = [...songs.values()].sort((a, b) => b.plays.size - a.plays.size).slice(0, MAX_PLAYED)
    .map(({ song, plays }) => ({ ...song, plays: [...plays] }));
  return history.length ? { playlists, history } : { playlists };
}

/** One "Artist - Title" per line; numbering, blank lines and playlist-file markers are ignored. */
function lines(text: string): ListedSong[] {
  const playlistFile = /^#EXTM3U/m.test(text);
  return text.split(/\r?\n|\r/).flatMap((raw) => {
    let line = raw.trim();
    if (playlistFile) {
      const entry = /^#EXTINF:[^,]*,(.+)$/.exec(line);
      if (!entry) return [];
      line = entry[1]!.trim();
    }
    line = line.replace(/^(?:\d{1,4}[.)]|[-•*])\s+/, "");
    if (!line || /^https?:\/\//i.test(line)) return [];
    const split = /\t+|\s+[-–—]\s+/.exec(line);
    if (!split?.index) return [{ title: line, artists: [] }];
    return [{ title: line.slice(split.index + split[0].length).trim() || line, artists: names(line.slice(0, split.index)) }];
  });
}

/** Reads the contents of a file, or pasted text when there is no file name. Lists without songs are left out. */
export function readSongLists(text: string, fileName?: string): SongList[] {
  const clean = text.replace(/^﻿/, "").trim();
  const title = fileName?.replace(/\.[^.]*$/, "").replace(/_+/g, " ").trim() || "Imported songs";
  const found = (/^[{[]/.test(clean) ? accountData(clean) : null) ?? table(clean, title) ?? [list(title, lines(clean))];
  return found.filter((item) => item.songs.length);
}

/** Text from a file's bytes: some services still export UTF-16. */
export function decodeSongFile(bytes: Uint8Array) {
  const wide = bytes[0] === 0xff && bytes[1] === 0xfe ? 0 : bytes[0] === 0xfe && bytes[1] === 0xff ? 1 : -1;
  if (wide < 0) return new TextDecoder().decode(bytes);
  const parts: string[] = [];
  for (let start = 2; start < bytes.length; start += 8192) {
    const units: number[] = [];
    for (let i = start; i + 1 < Math.min(bytes.length, start + 8192); i += 2) units.push(wide ? bytes[i]! << 8 | bytes[i + 1]! : bytes[i + 1]! << 8 | bytes[i]!);
    parts.push(String.fromCharCode(...units));
  }
  return parts.join("");
}

/** What to send for pasted text: a lone link is read by Mint, anything else is a list of songs. */
export function pastedImport(text: string): { link: string } | { playlists: SongList[] } {
  const value = text.trim();
  return /^(?:https?:\/\/|spotify:)\S+$/i.test(value) ? { link: value } : { playlists: readSongLists(value) };
}
