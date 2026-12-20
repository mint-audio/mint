// Albums, playlists and Liked Songs kept on this phone. Only the lists are saved: what is left to download is
// worked out from each list's songs, so stopping anywhere, or a song added later, needs no other bookkeeping.
import type { Track } from "../../types";

export type List = { kind: "album" | "playlist" | "likes"; id?: string; title: string; /** Its cover. */ thumb?: string };

/** A list, or the liked and recent songs Mint keeps by itself. */
export type Source = Omit<List, "kind"> & { kind: List["kind"] | "auto" };

/** One song of a list: ready (`track`), still to be added to Mint (`add`), or not ready yet (neither). */
export type Wanted = { id?: string; videoId?: string; track?: Track; add?(): Promise<Track> };

/** `ids` is every song the list brought here or shares with another list, so removing it leaves songs saved by hand. */
type Kept = Source & { ids: string[]; total: number; left: number; done: boolean; /** When all of it was last checked. */ at?: number };

export type Status = { state: "saving" | "queued" | "offline" | "wifi" | "partly" | "saved"; total: number; saved: number };

type Deps = {
  read<T>(key: string): T | undefined;
  write(key: string, value: unknown): void;
  saved(): Track[];
  songs(list: Source): Promise<Wanted[]>;
  /** `spare` is the space to leave free on the phone, in bytes. */
  download(track: Track, spare?: number): Promise<void>;
  /** What a downloaded song takes, in bytes. */
  size(track: Track): Promise<number>;
  remove(track: Track): Promise<void>;
  notify(text: string): void;
  now?(): number;
};

const minute = 60000;
const AUTO = "auto:";
/** What the songs Mint keeps by itself may take, and the space they always leave free. */
export const AUTO_LIMIT = 2e9;
const AUTO_SPARE = 1e9;
const key = (list: Pick<Source, "kind" | "id">) => `${list.kind}:${list.id ?? ""}`;
/** A song that can never be had, as opposed to one that failed or isn't ready. */
export class Unavailable extends Error {}
export class PhoneFull extends Error {
  constructor() { super("This device is almost full. Free up some space to download more."); }
}

/** Who the downloaded songs are by, most songs first. */
export function downloadArtists(tracks: Track[]) {
  const artists = new Map<string, { name: string; songs: number; thumb?: string }>();
  for (const { artist, thumb } of tracks) {
    if (!artist) continue;
    const entry = artists.get(artist) ?? { name: artist, songs: 0 };
    artists.set(artist, { ...entry, songs: entry.songs + 1, thumb: entry.thumb ?? thumb });
  }
  return [...artists.values()].sort((a, b) => b.songs - a.songs || a.name.localeCompare(b.name));
}

export type DownloadLists = ReturnType<typeof downloadLists>;

export function downloadLists(deps: Deps) {
  const now = deps.now ?? Date.now;
  let kept = deps.read<Kept[]>("downloadLists") ?? [];
  /** Songs removed by hand stay away, also when their list is checked again. */
  let skipped = new Set(deps.read<string[]>("downloadSkipped") ?? []);
  const due = new Set<string>(), asked = new Set<string>();
  const checked = new Map<string, { at: number; tries: number }>();
  const listeners = new Set<() => void>();
  let online = false, metered = false, mobileData = false, stopped = false;
  let wifiOnly = deps.read<boolean>("downloadWifiOnly") ?? true;
  let working = "", version = 0;
  let running: Promise<void> | undefined;

  const find = (id: string) => kept.find(list => key(list) === id);
  /** Songs nobody asked for by name never use mobile data. */
  const ready = (id = "") => !stopped && online && (!metered || (id !== AUTO && (mobileData || !wifiOnly)));
  function emit() { version++; for (const listen of listeners) listen(); }
  function save(next: Kept[]) { kept = next; deps.write("downloadLists", kept); emit(); }
  const update = (id: string, change: Partial<Kept>) => save(kept.map(list => key(list) === id ? { ...list, ...change } : list));
  function skip(next: Set<string>) { skipped = next; deps.write("downloadSkipped", [...next]); }

  async function fill(id: string) {
    const tries = checked.get(id)?.tries ?? 0;
    checked.set(id, { at: now(), tries: tries + 1 });
    let all: Wanted[];
    try { all = await deps.songs(find(id)!); }
    catch (error) {
      if (stopped || !find(id)) return;
      const gone = (error as { status?: number }).status === 404;
      if (asked.delete(id)) deps.notify(gone ? "This list isn't there any more." : "Couldn't load all the songs. Mint will try again.");
      if (gone) save(kept.filter(list => key(list) !== id));
      return;
    }
    if (stopped || !find(id)) return;
    const names = (song: { id?: string; videoId?: string }) => [song.id, song.videoId].filter(name => name !== undefined);
    const seen = new Set<string>();
    const songs = all.filter(song => {
      const same = names(song);
      const repeat = same.some(name => seen.has(name));
      same.forEach(name => seen.add(name));
      return !repeat;
    });
    if (asked.has(id)) skip(new Set([...skipped].filter(name => !seen.has(name))));
    const have = new Map(deps.saved().flatMap(track => names(track).map(name => [name, track.id] as const)));
    const ids = new Set(find(id)!.ids), listed = new Set(kept.flatMap(list => list.ids));
    const wanted = songs.filter(song => !names(song).some(name => skipped.has(name)));
    const todo = wanted.filter(song => {
      const here = names(song).map(name => have.get(name)).find(Boolean);
      if (here ? listed.has(here) : song.id) ids.add(here ?? song.id!);
      return !here;
    });
    let total = wanted.length, left = todo.length, failed = 0, full = false;
    const later = todo.some(song => !song.track && !song.add);
    update(id, { ids: [...ids], total, left, done: !left });
    for (const song of todo) {
      if (!song.track && !song.add) continue;
      if (!ready()) { if (!stopped) due.add(id); return; }
      try {
        const track = song.track ?? await song.add!();
        if (stopped || !find(id)) return;
        if (!deps.saved().some(saved => saved.id === track.id)) await deps.download({ ...track, ...song.videoId && { videoId: song.videoId } });
        if (stopped) return;
        // Removed while this song was on its way.
        if (!find(id)) { if (!kept.some(list => list.ids.includes(track.id))) await deps.remove(track); return; }
        ids.add(track.id);
        left--;
      } catch (error) {
        if (stopped || !find(id)) return;
        if (error instanceof Unavailable) { total--; left--; }
        else failed++;
        if (error instanceof PhoneFull) { full = true; if (asked.delete(id)) deps.notify(error.message); }
      }
      update(id, { ids: [...ids], total, left });
      if (full) return;
    }
    if (!failed && !later) checked.set(id, { at: now(), tries: 0 });
    update(id, !failed && !later ? { done: true, at: now() } : { done: false });
    if (asked.delete(id)) {
      const { title } = find(id)!;
      deps.notify(failed ? `${failed} ${failed === 1 ? "song" : "songs"} couldn't download. Mint will try again.`
        : later ? "Some songs aren't ready yet. Mint will download them later." : `“${title}” is ready offline.`);
    }
  }
  /** Liked and recent songs, most wanted first, until they fill their space. Ones further down make room for new ones. */
  async function fillAuto() {
    checked.set(AUTO, { at: now(), tries: (checked.get(AUTO)?.tries ?? 0) + 1 });
    let all: Wanted[];
    try { all = await deps.songs(find(AUTO)!); } catch { return; /* Tried again later. */ }
    if (stopped || !find(AUTO)) return;
    const wanted = new Map(all.flatMap(({ track }) => track && !skipped.has(track.id) ? [[track.id, track] as const] : []));
    const rank = new Map([...wanted.keys()].map((id, i) => [id, i]));
    const mine = new Set(find(AUTO)!.ids);
    const listed = (id: string) => kept.some(list => list.kind !== "auto" && list.ids.includes(id));
    const store = () => update(AUTO, { ids: [...mine], total: mine.size, left: 0, at: undefined });
    async function release(id: string) {
      const track = deps.saved().find(saved => saved.id === id);
      if (track && !listed(id)) await deps.remove(track);
      mine.delete(id);
      if (find(AUTO)) store();
    }
    const have = new Set(deps.saved().map(track => track.id));
    for (const id of [...mine]) if (!rank.has(id) || !have.has(id)) await release(id);
    const sizes = new Map<string, number>();
    let used = 0;
    async function hold(track: Track) {
      const size = await deps.size(track);
      mine.add(track.id);
      sizes.set(track.id, size);
      used += size;
    }
    // A song saved by hand is nobody's to remove, so it doesn't count.
    for (const track of wanted.values()) if (have.has(track.id) && (mine.has(track.id) || listed(track.id))) await hold(track);
    if (stopped || !find(AUTO)) return;
    store();
    const last = () => [...sizes.keys()].reduce<string | undefined>((a, b) => a !== undefined && rank.get(a)! > rank.get(b)! ? a : b, undefined);
    let failed = false;
    for (const [id, track] of wanted) {
      if (skipped.has(id) || deps.saved().some(saved => saved.id === id)) continue;
      const lowest = last();
      if (used >= AUTO_LIMIT && (lowest === undefined || rank.get(lowest)! < rank.get(id)!)) break;
      // Anything the listener asks for goes first.
      if (!ready(AUTO) || due.size) { if (!stopped) due.add(AUTO); return; }
      try { await deps.download(track, AUTO_SPARE); }
      catch (error) {
        if (stopped || !find(AUTO)) return;
        failed = true;
        if (error instanceof PhoneFull) break;
        continue;
      }
      if (stopped) return;
      // Turned off, or removed by hand, while this song was on its way.
      if (!find(AUTO) || skipped.has(id)) {
        if (!listed(id)) await deps.remove(track);
        if (!find(AUTO)) return;
        continue;
      }
      await hold(track);
      if (stopped || !find(AUTO)) return;
      store();
      for (let drop = last(); drop !== undefined && drop !== id && used - sizes.get(drop)! >= AUTO_LIMIT; drop = last()) {
        used -= sizes.get(drop)!;
        sizes.delete(drop);
        await release(drop);
        if (stopped || !find(AUTO)) return;
      }
    }
    if (!failed) checked.set(AUTO, { at: now(), tries: 0 });
    update(AUTO, failed ? { done: false } : { done: true, at: now() });
  }
  /** The next list that may download now. */
  function upcoming() {
    const id = [...due].find(other => other !== AUTO) ?? [...due][0];
    return id !== undefined && ready(id) ? id : undefined;
  }
  async function drain() {
    for (let id = upcoming(); id !== undefined; id = upcoming()) {
      due.delete(id);
      if (!find(id)) continue;
      working = id;
      emit();
      await (id === AUTO ? fillAuto() : fill(id));
    }
  }
  function start() {
    if (running || upcoming() === undefined) return emit();
    running = drain().finally(() => { running = undefined; working = ""; start(); });
  }
  /** Looks for lists to finish or check again. Finished albums don't change, so they stay out of it. */
  function wake() {
    for (const list of kept) {
      const id = key(list), last = checked.get(id);
      // Remembered across starts, unless the clock was set back since.
      const at = last?.at ?? (list.done && list.at !== undefined && list.at <= now() ? list.at : undefined);
      if (list.done && list.kind === "album") continue;
      const wait = list.done ? 15 * minute : Math.min(60, 5 * 2 ** ((last?.tries ?? 1) - 1)) * minute;
      if (id !== working && (at === undefined || now() - at >= wait)) due.add(id);
    }
    start();
  }
  async function drop(list: Pick<Source, "kind" | "id">) {
    const id = key(list), own = find(id);
    if (!own) return;
    due.delete(id);
    asked.delete(id);
    checked.delete(id);
    save(kept.filter(other => other !== own));
    const others = new Set(kept.flatMap(other => other.ids)), mine = new Set(own.ids);
    for (const track of deps.saved()) {
      if (find(id)) return update(id, { ids: [...new Set([...find(id)!.ids, ...own.ids])] }); // Asked for again meanwhile.
      if (mine.has(track.id) && !others.has(track.id)) await deps.remove(track);
    }
  }
  return {
    subscribe(listen: () => void) { listeners.add(listen); return () => { listeners.delete(listen); }; },
    snapshot: () => version,
    lists: () => kept.filter((list): list is Kept & List => list.kind !== "auto"),
    status(list: Pick<Source, "kind" | "id">): Status | undefined {
      const id = key(list), own = find(id);
      if (!own) return;
      const { total, left, done } = own;
      const state = done ? "saved" : working === id && ready(id) ? "saving" : !online ? "offline"
        : !ready(id) ? "wifi" : due.has(id) ? "queued" : "partly";
      return { state, total, saved: total - left };
    },
    /** The listener asks for a list: everything in it, also songs they removed by hand before. */
    keep(list: List) {
      const id = key(list);
      if (!find(id)) save([...kept, { kind: list.kind, id: list.id, title: list.title, thumb: list.thumb, ids: [], total: 0, left: 0, done: false }]);
      asked.add(id);
      due.add(id);
      start();
    },
    /** A kept list may have changed. */
    refresh(list: Pick<Source, "kind" | "id"> & { title?: string; thumb?: string }) {
      const id = key(list), own = find(id);
      if (!own) return;
      const { title = own.title, thumb = own.thumb } = list;
      update(id, { title, thumb, at: undefined }); // Closed before it is done, the next start goes on.
      due.add(id);
      start();
    },
    drop,
    /** Liked and recent songs, kept without asking for each. Turning it off removes the ones only it wanted. */
    async setAuto(on: boolean) {
      if (!on) return drop({ kind: "auto" });
      if (find(AUTO)) return;
      save([...kept, { kind: "auto", title: "", ids: [], total: 0, left: 0, done: false }]);
      due.add(AUTO);
      start();
    },
    /** Nothing is kept any more. The songs themselves are the caller's to remove. */
    clear() {
      for (const pending of [due, asked, checked]) pending.clear();
      if (skipped.size) skip(new Set());
      save([]);
    },
    /** One song was removed by hand. */
    skip(track: Track) {
      if (kept.length) skip(new Set([...skipped, track.id, ...track.videoId ? [track.videoId] : []]));
    },
    unskip(track: Track) {
      if (skipped.has(track.id)) skip(new Set([...skipped].filter(id => id !== track.id && id !== track.videoId)));
    },
    /** Mobile data waits for Wi-Fi unless the listener turns that off, or allows it until the connection changes. */
    connection(up: boolean, expensive: boolean) {
      if (expensive !== metered) mobileData = false;
      if (up && !online) for (const list of kept) if (!list.done) checked.delete(key(list));
      online = up;
      metered = expensive;
      wake();
    },
    ready: () => ready(),
    needsWifi: () => metered && !mobileData && wifiOnly,
    wifiOnly: () => wifiOnly,
    setWifiOnly(on: boolean) {
      wifiOnly = on;
      mobileData = false;
      deps.write("downloadWifiOnly", on);
      wake();
    },
    useMobileData() { mobileData = true; wake(); },
    wake,
    stop() { stopped = true; },
  };
}
