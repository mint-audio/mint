import { Platform } from "react-native";
import { randomUUID } from "expo-crypto";
import * as Secure from "expo-secure-store";
import * as SQLite from "expo-sqlite";
import * as FS from "expo-file-system/legacy";
import { File, Directory, Paths } from "expo-file-system";
import { fetch as nativeFetch } from "expo/fetch";
import { pictureUrl } from "@mint/client/picture";
import type { Client, Spoken, Track } from "../types";
import { PhoneFull } from "../features/library/downloads";
import { videoPath } from "../../../web/src/browser/music-video";
import { singCopies, singCopy, singFile, type SingCopy } from "@mint/client/sing";
import AudioModule from "expo-audio/build/AudioModule";
import { desktop } from "../desktop/bridge";
import { metered } from "./network";
import { answers } from "./answers";
import { openAnswers } from "./answerStore";
import { HttpError, send, unreachable, upgrades, type Session } from "./transport";

/** The app keeps covers for good. A new number lets go of the old ones: 2 is without black bars. */
const COVERS = "v2";

export const key = "mint.listener";

/** The record that says whether songs use less mobile data. */
export const DATA_SAVER = "dataSaver";

export type SavedSession = Session & { scope: string };
/** What stays after a session ends, so the same person finds their music again. */
export type SavedEntry = Omit<SavedSession, "token"> & { token?: string };

export const database = SQLite.openDatabaseSync("listener.db");
// "NORMAL" saves without waiting for the disk each time. Only a power cut can lose the last moments.
database.execSync(`PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
  CREATE TABLE IF NOT EXISTS records(scope TEXT, name TEXT, value TEXT, PRIMARY KEY(scope,name));`);
const answerStore = openAnswers(database);

const uuid = /^[\da-f-]{36}$/i;
/** The answers of Mint that are kept, for the next time and for offline. */
const KEPT = /^\/api\/(music\/|wrapped$|blends(\/[\da-f-]{36})?$|player\/(catalog|metadata|lyrics|credits|analysis|info)|library|catalog\/|ytmusic\/|people\/|themes(\/server)?$|help(\/|$)|features\/(home|[^/]+\/(screen|panel|artist|companion)))/;
/** Says nothing about anybody's music, so what is being read stays true. */
const ASIDE = /^\/api\/(devices|telemetry|realtime|player\/(items|queue))(\/|$)/;
/** The same for days once it is there, and lyrics are limited to 30 a minute. */
const SETTLED = /^\/api\/player\/(lyrics|analysis)\/[^/?]+$/;
const DAY = 86_400_000;
/** Songs that played or are up next may take this much, in bytes, and always leave the other free. */
const SONGS_LIMIT = 500e6, SONGS_SPARE = 1e9;
/** A song can get a better copy on the server, so an old one isn't kept for good. */
const SONGS_AGE = 3 * DAY;
type KeptSong = { id: string; bytes: number; at: number; /** The small copy, for mobile data. */ small?: boolean };

/** Songs on their way to `songsFolder`. */
const aheadFolder = (scope: string) => `${FS.cacheDirectory}ahead-${scope}/`;
/** Songs that played lately and the next ones of the queue, see `prepare`. */
const songsFolder = (scope: string) => `${FS.cacheDirectory}songs-${scope}/`;
const clearAhead = (scope: string) => FS.deleteAsync(aheadFolder(scope), { idempotent: true }).catch(() => {});
const folder = (scope: string) => `${FS.documentDirectory}mint-${scope}/`;
const save = (entry: SavedEntry) =>
  Secure.setItemAsync(key, JSON.stringify(entry), { keychainAccessible: Secure.WHEN_UNLOCKED_THIS_DEVICE_ONLY });

function clearCache(name: string) {
  const cached = new Directory(Paths.cache, name);
  if (cached.exists) cached.delete();
}

async function purge(scope: string) {
  database.runSync("DELETE FROM records WHERE scope=?", scope);
  try { answerStore.clear(scope); } catch { /* The rest still has to go. */ }
  clearCache(`voice-${scope}`);
  // Covers and lists for a car (plugins/car/MintCarArt.kt and MintCarLists.kt).
  clearCache("car-art");
  clearCache("car-lists");
  await clearAhead(scope);
  await FS.deleteAsync(songsFolder(scope), { idempotent: true }).catch(() => {});
  await FS.deleteAsync(folder(scope), { idempotent: true });
}

// App-wide, because a download from an ended session can still be using the same files.
const active = new Set<string>();

export async function signIn(server: string, email: string, password: string) {
  const result = await send<Session>(server, "/api/app-auth/login", "POST", { email: email.trim(), password });
  if (!result?.user?.id || !result.token?.startsWith("ma_") || Number.isNaN(Date.parse(result.expiresAt))) {
    throw new Error("This server does not support mobile sessions.");
  }
  const old = await restore().catch(() => null);
  const same = old?.server === server && old.user.id === result.user.id;
  const session = { user: result.user, expiresAt: result.expiresAt, token: result.token, server, scope: same ? old.scope : randomUUID() };
  await save(session);
  if (old && !same) await purge(old.scope).catch(() => {});
  return session;
}

export async function restore() {
  const saved = await Secure.getItemAsync(key);
  return saved ? JSON.parse(saved) as SavedEntry : null;
}

export function connect(session: SavedSession, expire: () => void) {
  const { scope, server, user, token } = session;
  const dir = folder(scope);
  let closed = false;
  let offline = false;
  let lost = () => {};
  const history = "/api/music/history";
  type Play = { eventId: string; trackId: string; listenedMs: number; startedAt: string; completed: boolean };
  const pendingPlays = () => read<Play[]>("pendingPlays") ?? [];
  const privateSession = () => read<{ privateSession: boolean }>("get:/api/music/preferences")?.privateSession;
  let replay: Promise<void> | undefined;
  /** What downloads show without a connection, and what the app opens with. */
  function needed() {
    const own = new Set(downloads().map(track => track.id)), lists = read<{ kind: string; id?: string }[]>("downloadLists") ?? [];
    return (path: string) => {
      if (/^\/api\/music\/(home|preferences|collections)$/.test(path)) return true;
      const [, song] = /^\/api\/player\/(?:lyrics|analysis|metadata|credits|info)\/([^/?]+)/.exec(path) ?? [];
      if (song) return own.has(song);
      return lists.some(({ kind, id }) => kind === "likes" ? path.startsWith("/api/music/likes") : !!id && path.includes(encodeURIComponent(id)));
    };
  }
  const kept = answers(answerStore, scope, { needed });
  /** `get:` and an address is what Mint last answered there. */
  function read<T>(name: string): T | undefined {
    if (closed) return;
    if (name.startsWith("get:")) return kept.read<T>(name.slice(4));
    const row = database.getFirstSync<{value: string}>("SELECT value FROM records WHERE scope=? AND name=?", scope, name);
    if (row) return JSON.parse(row.value);
  }
  function write(name: string, value: unknown) {
    if (closed) return;
    if (name.startsWith("get:")) kept.write(name.slice(4), value);
    else if (value === undefined) database.runSync("DELETE FROM records WHERE scope=? AND name=?", scope, name);
    else database.runSync("INSERT OR REPLACE INTO records VALUES(?,?,?)", scope, name, JSON.stringify(value));
  }
  /** Only the server ends a session: it renews them, and this phone's clock may be wrong. */
  function check() {
    if (closed) throw new HttpError(401, "Sign in again.");
  }
  // A late answer to an old connection must not end the next one.
  function expired() { if (!closed) expire(); }
  /** Reads under way, which several parts of a page share. */
  const reads = new Map<string, Promise<unknown>>();
  /** Which question the kept answer is to, because an earlier one can be answered later. */
  const answered = new Map<string, number>();
  let asked = 0;
  async function request<T>(path: string, method = "GET", data?: unknown, signal?: AbortSignal): Promise<T> {
    check();
    if (method !== "GET") {
      if (ASIDE.test(path)) return ask<T>(path, method, data, signal);
      // What was asked before a change doesn't answer for after it.
      reads.clear();
      const result = await ask<T>(path, method, data, signal).finally(() => reads.clear());
      renewLists(path);
      return result;
    }
    const known = SETTLED.test(path) ? kept.fresh<{ lyrics?: unknown; result?: unknown }>(path, DAY) : undefined;
    if (known?.lyrics || known?.result) return known as T;
    // One that can be stopped is nobody else's.
    if (signal) return ask<T>(path, method, data, signal);
    const running = reads.get(path) as Promise<T> | undefined;
    if (running) return running;
    const mine = ask<T>(path, method, data).finally(() => { if (reads.get(path) === mine) reads.delete(path); });
    reads.set(path, mine);
    return mine;
  }
  const renewing = new Map<string, ReturnType<typeof setTimeout>>();
  /** After a change to one album, artist or playlist, the kept list it is in is asked for again, so it is right the next time. */
  function renewLists(path: string) {
    const [, list] = /^(\/api\/music\/(?:albums|artist-follows|collections)|\/api\/blends)\/./.exec(path) ?? [];
    if (!list) return;
    clearTimeout(renewing.get(list));
    renewing.set(list, setTimeout(() => {
      renewing.delete(list);
      if (!closed && !offline && read(`get:${list}`) !== undefined) request(list).catch(() => {});
    }, 500));
  }
  async function ask<T>(path: string, method: string, data?: unknown, signal?: AbortSignal): Promise<T> {
    const turn = ++asked;
    const cache = method === "GET" && KEPT.test(path)
      && !/[?&]q=[^&]/.test(path); // What somebody typed is rarely asked for again, and every answer would stay.
    try {
      if (offline && path !== "/api/browser-auth/session") throw new Error("Connect to Mint to do this.");
      const result = await send<T>(server, path, method, data, token, signal);
      if (cache && turn > (answered.get(path) ?? 0)) { answered.set(path, turn); write(`get:${path}`, result); }
      if (path === "/api/music/preferences" && method === "PATCH") {
        const prefs = read<object>(`get:${path}`) ?? {};
        write(`get:${path}`, { ...prefs, ...data as object });
        answered.set(path, ++asked);
      }
      if ((path === history && method === "DELETE" && !data) ||
          (path === "/api/music/preferences" && privateSession())) write("pendingPlays", undefined);
      return result;
    } catch (error) {
      if (!unreachable(error)) {
        if (error instanceof HttpError && error.status === 401) expired();
        throw error;
      }
      if (!offline && !closed && path !== "/api/browser-auth/session") lost();
      const saved = cache ? read<T>(`get:${path}`) : undefined;
      if (saved !== undefined) return saved;
      throw error;
    }
  }
  async function replayHistory() {
    while (!closed && !offline && !privateSession()) {
      const play = pendingPlays()[0];
      if (!play) return;
      try {
        await request(history, "POST", play);
      } catch (error) {
        if (!(error instanceof HttpError) || ![400, 403, 404, 422].includes(error.status)) return;
      }
      write("pendingPlays", pendingPlays().filter(item => item.eventId !== play.eventId));
    }
  }
  function flushHistory() {
    return replay ??= replayHistory().finally(() => { replay = undefined; });
  }
  function stream(id: string, small = false) {
    check();
    if (!uuid.test(id)) throw new Error("This recording is not in your library yet.");
    const format = Platform.OS === "ios" ? small ? "mp3-small" : "mp3" : small ? "opus" : "";
    return {
      uri: `${server}/api/player/audio/${id}${format && `?format=${format}`}`,
      headers: { Authorization: `Bearer ${token}` },
    };
  }
  /** Songs Mint couldn't make a small copy of, so data saver leaves them alone. */
  const plain = new Set<string>();
  const saving = (id: string) => metered() && !plain.has(id) && !!read<boolean>(DATA_SAVER);
  /** The small copy when data saver wants one. The server makes it first, so nobody waits long for that, and an older server has none. */
  async function smallest(id: string) {
    const small = stream(id, true);
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), 8000);
    try {
      const { ok } = await nativeFetch(small.uri, { method: "HEAD", credentials: "omit", redirect: "error", signal: controller.signal, headers: small.headers });
      if (ok) return small;
    } catch { /* The song itself is better than nothing. */ }
    finally { clearTimeout(timer); }
    return stream(id);
  }
  let saved: Track[] | undefined;
  /** Kept in memory, because it is asked for once per song of a list. */
  const downloads = () => closed ? [] : saved ??= read<Track[]>("downloads") ?? [];
  const setDownloads = (next: Track[]) => { write("downloads", next); saved = next; };
  const fileName = (id: string) => `${id}${Platform.OS === "ios" ? ".mp3" : ".media"}`;
  const local = (id: string) => `${dir}${fileName(id)}`;
  /** Moves a finished download into place, if it really is a song. Gives its size. */
  async function keep(result: FS.FileSystemDownloadResult, temp: string, to: string) {
    if (result.status === 401) expired();
    check();
    const info = await FS.getInfoAsync(temp);
    const mime = result.mimeType ?? Object.entries(result.headers).find(([k]) => k.toLowerCase() === "content-type")?.[1];
    if (result.status !== 200 || !info.exists || !info.size || !mime?.startsWith("audio/")) {
      throw new Error("Audio unavailable. Try again later.");
    }
    await FS.moveAsync({ from: temp, to });
    return info.size;
  }
  /** Saved covers by the address Mint gives, so every `url()` shows them without a connection. */
  const covers = new Map(Object.entries(read<Record<string, string>>("covers") ?? {}));
  const coversComing = new Map<string, Promise<boolean>>();
  async function fetchCover(path: string, address: string) {
    const name = `${COVERS}-${randomUUID()}`, file = `${dir}cover-${name}`, old = covers.get(path);
    let saved = false;
    try {
      await FS.makeDirectoryAsync(dir, { intermediates: true });
      // Covers are public and can be on another host, so the session's token stays out of this.
      const result = await FS.downloadAsync(address, file);
      const mime = Object.entries(result.headers).find(([k]) => k.toLowerCase() === "content-type")?.[1];
      saved = !closed && result.status === 200 && !!mime?.startsWith("image/");
    } catch { /* Tried again later. */ }
    if (saved) {
      covers.set(path, name);
      write("covers", Object.fromEntries(covers));
      if (old) await FS.deleteAsync(`${dir}cover-${old}`, { idempotent: true }).catch(() => {});
    } else await FS.deleteAsync(file, { idempotent: true }).catch(() => {});
    return saved;
  }
  /** Lines of whoever hosts the music that are fetched before they are said. */
  const lines = new Map<string, Promise<Spoken>>();
  async function render(path: string): Promise<Spoken> {
    check();
    if (offline) throw new Error("Voice service is offline.");
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), 25000);
    try {
      const response = await nativeFetch(`${server}${path}`, {
        credentials: "omit", redirect: "error", signal: controller.signal,
        headers: { Authorization: `Bearer ${token}` },
      });
      if (response.status === 401) expired();
      if (!response.ok || !response.headers.get("content-type")?.startsWith("audio/mpeg")) throw new Error("Voice unavailable.");
      const bytes = new Uint8Array(await response.arrayBuffer());
      check();
      const voices = new Directory(Paths.cache, `voice-${scope}`);
      voices.create({ idempotent: true });
      const file = new File(voices, `${randomUUID()}.mp3`);
      file.create();
      file.write(bytes);
      return { uri: file.uri, dispose() { if (file.exists) file.delete(); } };
    } finally { clearTimeout(timer); }
  }
  function remote(path: string) {
    try {
      const url = new URL(pictureUrl(path), server);
      if (url.origin === server && url.pathname.startsWith("/api/artwork/")) url.searchParams.set("v", COVERS);
      return url.protocol === "https:" || url.origin === server ? url.href : "";
    } catch { return ""; }
  }
  /** Keeps a cover on this phone. False when it couldn't. */
  async function cover(path?: string) {
    const address = path && remote(path), saved = path && covers.get(path);
    if (!path || !address || saved && (saved.startsWith(`${COVERS}-`) || !path.startsWith("/api/artwork/"))) return true;
    if (offline || closed) return false;
    const job = coversComing.get(path) ?? fetchCover(path, address).finally(() => coversComing.delete(path));
    coversComing.set(path, job);
    return job;
  }
  /** Drops covers nothing on this phone uses any more. */
  async function tidyCovers() {
    if (closed) return;
    const used = new Set([...downloads(), ...read<{ thumb?: string }[]>("downloadLists") ?? []].map(item => item.thumb));
    const unused = [...covers].filter(([path]) => !used.has(path));
    if (!unused.length) return;
    for (const [path] of unused) covers.delete(path);
    write("covers", Object.fromEntries(covers));
    for (const [, name] of unused) await FS.deleteAsync(`${dir}cover-${name}`, { idempotent: true });
  }
  /** Counts Remove all, so a song on its way at that moment doesn't land afterwards. */
  let wipes = 0;
  async function download(track: Track, spare = 100e6) {
    const source = stream(track.id);
    const job = `${scope}/${track.id}`;
    if (active.has(job)) throw new Error("Already downloading.");
    if (offline) throw new Error("Go online to download music.");
    active.add(job);
    const before = wipes;
    const temp = `${dir}${track.id}.part`;
    try {
      if (await FS.getFreeDiskStorageAsync().catch(() => Infinity) < spare) throw new PhoneFull();
      await FS.makeDirectoryAsync(dir, { intermediates: true });
      const result = await FS.downloadAsync(`${source.uri}${source.uri.includes("?") ? "&" : "?"}download=1`, temp, { headers: source.headers }).catch(error => { if (!closed) lost(); throw error; });
      if (unreachable(new HttpError(result.status, "")) && !closed) lost();
      if (result.status === 402) { upgrades.heard?.("downloads"); throw new HttpError(402, "Downloads are not part of your plan."); }
      await keep(result, temp, local(track.id));
      if (closed || wipes !== before) {
        await FS.deleteAsync(local(track.id), { idempotent: true });
        throw new Error("Download stopped.");
      } else {
        setDownloads([track, ...downloads().filter(t => t.id !== track.id)]);
        await cover(track.thumb);
      }
    } finally {
      await FS.deleteAsync(temp, { idempotent: true }).catch(() => {});
      active.delete(job);
    }
  }
  async function remove(track: Track) {
    stream(track.id);
    await FS.deleteAsync(local(track.id), { idempotent: true });
    setDownloads(downloads().filter(t => t.id !== track.id));
    await tidyCovers();
  }
  /** What one downloaded song takes, in bytes. */
  async function songSize({ id }: Track) {
    const info = await FS.getInfoAsync(local(id));
    return info.exists ? info.size : 0;
  }
  /** Everything downloaded, in bytes. */
  async function size() {
    const info = await FS.getInfoAsync(dir);
    return info.exists ? info.size : 0;
  }
  async function removeAll() {
    check();
    wipes++;
    const gone = new Set<string>();
    try {
      for (const { id } of downloads()) {
        await FS.deleteAsync(local(id), { idempotent: true });
        gone.add(id);
      }
    } finally { setDownloads(downloads().filter(t => !gone.has(t.id))); }
    await tidyCovers();
  }
  const ahead = aheadFolder(scope), songs = songsFolder(scope);
  /** Songs on this phone that aren't downloads, longest unplayed first. */
  const ready = new Map((read<KeptSong[]>("keptSongs") ?? []).map(song => [song.id, song]));
  /** A full phone must not keep a song from playing. */
  const saveReady = () => { try { write("keptSongs", [...ready.values()]); } catch { /* Saved with the next change. */ } };
  let playingId = "";
  let wanted: string[] = [];
  let fetching: { id: string; job: FS.DownloadResumable } | undefined;
  // Left behind when the app was closed.
  void clearAhead(scope);
  function drop(id: string) {
    if (ready.delete(id)) saveReady();
    void FS.deleteAsync(`${songs}${fileName(id)}`, { idempotent: true }).catch(() => {});
  }
  /** Not too old, and not the small copy when the song itself costs nothing. */
  function good(id: string) {
    const song = ready.get(id);
    return !!song && (offline || Math.abs(Date.now() - song.at) < SONGS_AGE && !(song.small && !metered()));
  }
  /** Lets go of what played longest ago, until the rest fits. */
  async function tidySongs() {
    const full = await FS.getFreeDiskStorageAsync().catch(() => Infinity) < SONGS_SPARE;
    let size = [...ready.values()].reduce((sum, { bytes }) => sum + bytes, 0);
    for (const { id, bytes } of [...ready.values()]) {
      if (id === playingId || wanted.includes(id) || !full && size <= SONGS_LIMIT && good(id)) continue;
      size -= bytes;
      drop(id);
    }
  }
  /** The phone may have made room by itself. */
  async function checkSongs() {
    for (const id of wanted) if (ready.has(id) && id !== playingId && (!good(id) || !(await FS.getInfoAsync(`${songs}${fileName(id)}`)).exists)) drop(id);
  }
  async function fetchAhead() {
    const missing = () => closed || offline || !wanted.length ? undefined
      : wanted.find(id => !ready.has(id) && !downloads().some(t => t.id === id));
    for (let id = missing(); id && !fetching; id = missing()) {
      const small = saving(id), source = stream(id, small), temp = `${ahead}${id}.part`;
      const job = FS.createDownloadResumable(source.uri, temp, { headers: source.headers });
      fetching = { id, job };
      try {
        await FS.makeDirectoryAsync(ahead, { intermediates: true });
        const result = await job.downloadAsync();
        // Nothing comes back from a cancelled one.
        if (result) {
          if (small && result.status >= 400 && result.status !== 401) { plain.add(id); continue; }
          await FS.makeDirectoryAsync(songs, { intermediates: true });
          const bytes = await keep(result, temp, `${songs}${fileName(id)}`);
          ready.delete(id);
          ready.set(id, { id, bytes, at: Date.now(), ...small && { small } });
          saveReady();
          await tidySongs();
        }
      } catch {
        if (small) plain.add(id);
        return; // The player asks again later.
      }
      finally {
        await FS.deleteAsync(temp, { idempotent: true }).catch(() => {});
        fetching = undefined;
      }
    }
  }
  /** fetch for shared web modules (apps/web catalog and import pipeline): same-origin API paths with this session's token. */
  const apiFetch: typeof fetch = async (input, init) => {
    check();
    if (offline) throw new Error("Connect to Mint to do this.");
    const url = new URL(typeof input === "string" ? input : input instanceof URL ? input.href : input.url, server);
    if (url.origin !== server || !url.pathname.startsWith("/api/") || url.pathname.startsWith("/api/admin/")) throw new Error("Invalid listener endpoint.");
    const headers = new Headers(init?.headers);
    headers.set("Authorization", `Bearer ${token}`);
    const response = await fetch(url.href, { ...init, headers, credentials: "omit", mode: undefined, redirect: "error",
      // React Native does "no-store" by adding "?_=…" to the address, which is then another address.
      cache: undefined });
    if (response.status === 401) expired();
    return response;
  };
  const client: Client = {
    server, user, read, write, fetch: apiFetch,
    video(id) {
      check();
      return { uri: `${server}${videoPath(id)}/file`, headers: { Authorization: `Bearer ${token}` } };
    },
    studio: path => ({ uri: `${server}/api/app-auth/studio${path ? `?to=${encodeURIComponent(path)}` : ""}`, headers: { Authorization: `Bearer ${token}` } }),
    pluginFile: (feature, path) => ({ uri: `${server}/api/features/${encodeURIComponent(feature)}/call/${path}`, headers: { Authorization: `Bearer ${token}` } }),
    async request<T>(path: string, method = "GET", data?: unknown, signal?: AbortSignal): Promise<T> {
      if (method !== "POST" || path !== history) return request<T>(path, method, data, signal);
      check();
      if (!privateSession()) {
        // Rust deduplicates eventId and enforces the private-session and clear-history cutoffs.
        write("pendingPlays", [...pendingPlays(), data as Play]);
        await flushHistory();
      }
      return undefined as T;
    },
    speech(path) {
      const ready = lines.get(path);
      lines.delete(path);
      return ready ?? render(path);
    },
    prepareSpeech(path) {
      if (closed || offline || lines.has(path)) return;
      const line = render(path);
      lines.set(path, line);
      line.catch(() => lines.delete(path));
      for (const [old, file] of lines) if (lines.size > 3) {
        lines.delete(old);
        void file.then(spoken => spoken.dispose(), () => {});
      }
    },
    url(path) {
      if (!path) return "";
      const saved = covers.get(path);
      return saved ? `${dir}cover-${saved}` : remote(path);
    },
    offline: () => offline,
    prepare(next, playing) {
      if (closed) return;
      wanted = next.map(song => song.id).filter(id => uuid.test(id));
      playingId = playing.id;
      if (!fetching) void checkSongs().then(() => { if (!fetching) return fetchAhead(); }).catch(() => {});
      else if (!wanted.includes(fetching.id)) void fetching.job.cancelAsync().catch(() => {});
    },
    prepared: track => ready.has(track.id),
    saved: {
      async size() {
        const info = await FS.getInfoAsync(songs);
        return (info.exists ? info.size : 0) + kept.size();
      },
      async clear() {
        for (const id of [...ready.keys()]) if (id !== playingId) drop(id);
        kept.clear();
      },
    },
    // The player's own sound stage mixes the singer back in (plugins/dsp/MintDspProcessor.java).
    ...((desktop || Platform.OS === "android" && "setMintVoice" in (AudioModule?.AudioPlayer?.prototype ?? {})) && { sing: {
      ...singCopies(id => request<{ state: SingCopy }>(singCopy(id), "POST")),
      source: (id: string) => ({ uri: `${server}${singFile(id)}`, headers: { Authorization: `Bearer ${token}` } }),
    } }),
    async audio(track, again) {
      const source = stream(track.id);
      if (downloads().some(t => t.id === track.id)) {
        const uri = local(track.id);
        if ((await FS.getInfoAsync(uri)).exists) return { uri };
      }
      if (again) drop(track.id);
      const song = ready.get(track.id);
      if (song && good(track.id)) {
        const uri = `${songs}${fileName(track.id)}`;
        if ((await FS.getInfoAsync(uri)).exists) {
          ready.delete(track.id);
          ready.set(track.id, song);
          saveReady();
          return { uri };
        }
        drop(track.id);
      }
      // Needed now, so it is streamed instead of fetched twice.
      wanted = wanted.filter(id => id !== track.id);
      if (fetching?.id === track.id) void fetching.job.cancelAsync().catch(() => {});
      if (offline) throw new Error("Choose a downloaded song while offline.");
      return !again && saving(track.id) ? smallest(track.id) : source;
    },
  };
  return {
    closed: () => closed,
    client, downloads, download, remove, removeAll, size, songSize, cover, flushHistory, pendingPlays,
    setOffline(value: boolean) { offline = value; },
    /** Called when a request finds no server, so the app can check whether Mint is down. */
    onLost(listen: () => void) { lost = listen; },
    /** The session ended by itself: forget the token and keep everything else for the same person. */
    async suspend() {
      if (closed) return;
      closed = true;
      // Best effort: the server already refuses this token, and a locked phone can refuse the write.
      try { clearCache(`voice-${scope}`); } catch { /* Cache only. */ }
      void clearAhead(scope);
      const { token: _ended, ...entry } = session;
      await save(entry).catch(() => {});
    },
    /** Also clears an account whose session ended while the sign-out question was open. */
    async logout() {
      closed = true;
      if (!offline) void send(server, "/api/browser-auth/logout", "POST", {}, token).catch(() => {});
      await Secure.deleteItemAsync(key);
      await purge(scope);
    },
  };
}

const shared = new Map<string, { account: ReturnType<typeof connect>; expire?: () => void }>();

/** One account per sign-in for the app and the car screen. Only the app says what happens when it expires. */
export function share(session: SavedSession, expire?: () => void) {
  let entry = shared.get(session.scope);
  if (!entry || entry.account.closed()) {
    entry = { account: connect(session, () => shared.get(session.scope)?.expire?.()) };
    shared.set(session.scope, entry);
  }
  if (expire) entry.expire = expire;
  return entry.account;
}
