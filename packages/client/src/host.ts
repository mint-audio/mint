// What Mint does for a plugin that hosts the music (`player.host` in its plugin.json), on every device: it takes a set of
// songs with a line to say, queues it, speaks over its first song, tells the plugin how the songs went down and asks for
// the next set in time. It knows nothing about taste or scripts: choosing and writing is the plugin's work.
//
// The player's reports drive it, so a new set is lined up before the last one ends, also behind a lock screen, where
// phones hold timers back. No page has to be open. docs/feature-plugins.md, section 13.

/** A song that left the player before this counts against the set that chose it; two of them change the direction. */
export const EARLY_MS = 20_000;
/** A failed try at the next set waits this long. */
const RETRY = 15_000, SOON = 3000, STARTING = 10_000;
/** How long the opening waits for a line that is still being written, and a late line for its sound. */
const WRITTEN = 2500, SOUND = 25_000;
const MAX_HEARD = 200, MAX_SAY = 900;
/** Mint passes questions of up to 64 KB on. */
const MOST = 30_000;

/** Whether a song that just left the player was heard to the end. Both in milliseconds. */
export const heardOut = ({ time, duration }: { time: number; duration: number }) =>
  duration > 0 && (time >= duration * .85 || duration - time < 4000);

/** A lighter or darker shade of a colour of the plugin's, for the host's screen. */
export const shade = (color: string, by: number) => `#${[1, 3, 5].map(at => Math.min(255, Math.round(parseInt(color.slice(at, at + 2), 16) * by)).toString(16).padStart(2, "0")).join("")}`;

export type HostSong = { id: string; duration?: number };
export type HostVoice = { language: string; accents: string[]; listen: string; rate: number; pitch: number; female: boolean; /** The plugin's page for voices knows this one. */ own?: string };
/** Somebody who can present the music: a name with a voice. */
export type HostPerson = { id: string; name: string; title: string; label: string; group: string; about: string; asks: string; hint: string; voice: HostVoice };
export type HostChip = { id: string; label: string };
/** `sound` is the plugin's address of this line spoken by its server. Without one the device speaks. */
export type HostLine = { text: string; sound?: string };
/** Why a set is wanted. */
export type HostWhy = "opening" | "pivot" | "request" | "shift" | "next";
export type HostSet<S extends HostSong> = {
  id: string; name: string; songs: S[]; line: HostLine; /** A better line may come. */ writing: boolean;
  /** The plugin's own note about the set, which comes back with the next question. */ about: unknown;
};
/** Sets for a phone without a connection. `fits` are the words that ask for one. */
type KeptSet = { id: string; name: string; songs: string[]; lines: { why?: HostWhy[]; from?: number; to?: number; text: string }[]; about: unknown; fits: string[]; used?: number };
type Kept = { at: number; who: string; songs: string[]; sets: KeptSet[] };
type Heard = { song: string; set: string; about: unknown; ms: number; what: "out" | "left" | "liked" | "unliked" } | { set: string; about: unknown; name: string; songs: string[]; what: "begun"; at: number };

/** What the player says, twice a second while it plays. Times are in milliseconds. */
export type HostReport<S extends HostSong> = {
  current?: S; /** The songs after this one. */ coming: S[];
  /** Where the song is in the queue, for players that go back to the first song after the last. */ index: number;
  time: number; duration: number; playing: boolean; failed: boolean; /** A sleep timer stopped the music. */ slept: boolean;
  /** The last song ended with nothing after it, where the player can tell. */ over?: boolean;
  offline: boolean; downloads: readonly S[]; liked: ReadonlySet<string>;
  /** The queue is everyone's. */ jam: boolean; /** The listener wants to hear the lines. */ spoken: boolean;
};
export type HostIo<S extends HostSong> = {
  ask(body: Record<string, unknown>): Promise<unknown>;
  read<T>(key: string): T | undefined; write(key: string, value: unknown): void;
  play(songs: S[]): void | Promise<boolean>; enqueue(songs: S[]): void | Promise<unknown>;
  /** Says the line with the music lowered. */ speak(line: HostLine, person: HostPerson): void;
  /** Has the line's sound ready before it is said. */ prepare(line: HostLine, person: HostPerson): void | Promise<unknown>;
  /** Keeps Autoplay out while the host picks. */ hold?(on: boolean): void;
  /** What this device remembered of the time when the host was a part of Mint. */ before?(): unknown;
  /** The next set is chosen as soon as one begins, and music starts before its line is ready. */ early?: boolean;
  /** In a Jam one set goes into everybody's queue, and no more. */ oneInJam?: boolean;
  name: string;
};
export type HostView = {
  active: boolean; busy: boolean; line: string; /** Counts spoken lines, so the same words twice still count as talking. */ said: number;
  message: string; /** The set that is on. */ set: string; person: HostPerson | undefined; people: readonly HostPerson[]; chips: readonly HostChip[];
};
type Entry<S extends HostSong> = { set: HostSet<S>; begun: boolean; ready: Promise<unknown> };
type Answer<S extends HostSong> = { set?: HostSet<S>; soon?: boolean; message?: string };
export type Host<S extends HostSong> = ReturnType<typeof createHost<S>>;

const text = (value: unknown, most: number) => typeof value === "string" ? value.trim().slice(0, most) : "";
const list = (value: unknown): Record<string, unknown>[] => Array.isArray(value) ? value.filter(item => item && typeof item === "object") : [];
const words = (value: unknown, most: number) => Array.isArray(value) ? value.filter((item): item is string => typeof item === "string").slice(0, most) : [];
const number = (value: unknown, low: number, high: number, usual: number) => typeof value === "number" && Number.isFinite(value) ? Math.min(high, Math.max(low, value)) : usual;
/** An address of the plugin's own calls. */
const address = (value: unknown) => typeof value === "string" && /^[\w-]+(\/[\w-]+){0,5}$/.test(value) && value.length <= 200 ? value : undefined;

export function readPeople(value: unknown): HostPerson[] {
  return list(value).slice(0, 60).flatMap(given => {
    const id = text(given.id, 40), name = text(given.name, 60), voice = (given.voice ?? {}) as Record<string, unknown>;
    if (!id || !name) return [];
    const language = text(voice.language, 10) || "en", own = text(voice.own, 60);
    return [{ id, name, title: text(given.title, 60) || name, label: text(given.label, 80) || name, group: text(given.group, 40), about: text(given.about, 200),
      asks: text(given.asks, 200), hint: text(given.hint, 200),
      voice: { language, accents: words(voice.accents, 6), listen: text(voice.listen, 20) || language, rate: number(voice.rate, .5, 2, 1), pitch: number(voice.pitch, .5, 2, 1), female: voice.female === true, ...(own && { own }) } }];
  });
}
export const readChips = (value: unknown): HostChip[] => list(value).slice(0, 12).flatMap(given => {
  const id = text(given.id, 120), label = text(given.label, 80);
  return id && label ? [{ id, label }] : [];
});
function readLine(given: Record<string, unknown>): HostLine {
  const sound = address(given.sound);
  return { text: text(given.say, MAX_SAY), ...(sound && { sound }) };
}
function readSet<S extends HostSong>(value: unknown): HostSet<S> | undefined {
  const given = value as Record<string, unknown> | null | undefined, id = text(given?.id, 80);
  // Mint's server put the songs in, so they are whole.
  const songs = list(given?.songs).filter(song => typeof song.id === "string").slice(0, 25) as unknown as S[];
  return given && id && songs.length ? { id, name: text(given.name, 80), songs, line: readLine(given), writing: given.writing === true, about: given.about ?? null } : undefined;
}
const WHYS: readonly HostWhy[] = ["opening", "pivot", "request", "shift", "next"];
function readKept(value: unknown): KeptSet[] {
  return list(value).slice(0, 80).flatMap(given => {
    const id = text(given.id, 80), songs = words(given.songs, 25);
    if (!id || !songs.length) return [];
    const lines = list(given.lines).slice(0, 30).flatMap(line => {
      const say = text(line.text, MAX_SAY);
      const hour = (value: unknown) => typeof value === "number" && value >= 0 && value <= 24 ? value : undefined;
      return say ? [{ text: say, from: hour(line.from), to: hour(line.to), ...(Array.isArray(line.why) && { why: WHYS.filter(why => (line.why as unknown[]).includes(why)) }) }] : [];
    });
    return [{ id, name: text(given.name, 80), songs, lines, about: given.about ?? null, fits: words(given.fits, 40).map(word => word.toLowerCase()).filter(Boolean) }];
  });
}
const spaced = (value: string) => ` ${value.toLowerCase().replace(/[^\p{L}\p{N}&'’]+/gu, " ").trim()} `;

/** The latest of everything, if it is too much for one question. */
function lighter(value: unknown): unknown {
  if (JSON.stringify(value).length < 1.5 * MOST) return value;
  const cut = (value: unknown): unknown => Array.isArray(value) ? value.slice(-150).map(cut)
    : value && typeof value === "object" ? Object.fromEntries(Object.entries(value).slice(-200).map(([key, inner]) => [key, cut(inner)])) : value;
  return cut(value);
}

export function createHost<S extends HostSong>(io: HostIo<S>, random: () => number = Math.random) {
  let now: HostReport<S> | undefined;
  let planned: Entry<S>[] = [];
  /** Changes with every new start, so answers to an older one are dropped. */
  let token = 0;
  let last: { id?: string; index: number; time: number; duration: number; playing: boolean; slept: boolean; alone: boolean } | undefined;
  /** Started, but the player has not reported one of our songs yet. */
  let starting = 0;
  /** The last song ended with nothing after it. */
  let dry = false;
  let planning = false, tried = 0, retry = RETRY, early = 0;
  let met = 0, meeting: Promise<void> | undefined, keeping = false, telling = false;
  /** Songs of the current set that have been on. */
  const heard = new Set<string | undefined>();
  let wake: ReturnType<typeof setTimeout> | undefined;
  const listeners = new Set<() => void>();
  let events = io.read<Heard[]>("heard") ?? [];
  const session = `${Date.now().toString(36)}${Math.floor(random() * 1e9).toString(36)}`;

  const known = io.read<{ people?: unknown; chips?: unknown }>("people");
  const first = readPeople(known?.people);
  const chosen = (people: readonly HostPerson[]) => people.find(({ id }) => id === io.read<string>("who")) ?? people[0];
  let view: HostView = { active: false, busy: false, line: io.read<string>("line") ?? "", said: 0, message: "", set: "", people: first, person: chosen(first), chips: readChips(known?.chips) };

  function show(fields: Partial<HostView>) {
    view = { ...view, ...fields };
    listeners.forEach(fn => fn());
  }
  const playing = () => planned.find(entry => entry.begun);
  const has = (entry: Entry<S>, id?: string) => entry.set.songs.some(song => song.id === id);
  const ours = (id?: string) => planned.some(entry => has(entry, id));
  const says = (message: string) => `The ${io.name} ${message}`;

  /** What every question carries: who presents, and what time it is for the listener. */
  const ask = (what: string, more: Record<string, unknown> = {}) => io.ask({ do: what, session, who: io.read<string>("who"), offset: -new Date().getTimezoneOffset(), ...more }) as Promise<Record<string, unknown>>;

  function note(...more: Heard[]) {
    events = [...events, ...more].slice(-MAX_HEARD);
    io.write("heard", events);
  }
  /** Takes what was heard along with a question; it stays here until the plugin has it. */
  async function withHeard<T>(send: (heard: Heard[]) => Promise<T>) {
    if (telling) return send([]);
    telling = true;
    let size = 0;
    const sent = events.filter(event => (size += JSON.stringify(event).length) < MOST);
    try {
      const answer = await send(sent);
      if (sent.length) { events = events.filter(event => !sent.includes(event)); io.write("heard", events); }
      return answer;
    } finally { telling = false; }
  }
  const tell = () => events.length && now && !now.offline ? void withHeard(heard => ask("heard", { heard })).catch(() => undefined) : undefined;

  /** Who there is to choose from, and what to ask for. Kept, so a phone without a connection knows them too. */
  function meet(again = false): Promise<void> {
    if (now?.offline || !again && met && view.people.length) return Promise.resolve();
    return meeting ??= (async () => {
      const before = io.read("moved") ? undefined : io.before?.();
      const answer = await ask("hello", before === undefined ? {} : { before: lighter(before) });
      met = Date.now();
      if (before !== undefined) io.write("moved", true);
      const people = readPeople(answer.people), chips = readChips(answer.chips);
      io.write("people", { people, chips });
      show({ people, person: chosen(people), chips });
      keep();
      tell();
    })().catch(() => undefined).finally(() => { meeting = undefined; });
  }

  /** A reserve of sets out of the downloads, for when there is no connection. */
  function keep() {
    const songs = now?.downloads.slice(0, 1000).map(({ id }) => id) ?? [], who = view.person?.id;
    if (!now || now.offline || keeping || !songs.length || !who) return;
    const old = io.read<Kept>("kept");
    if (old && old.who === who && Date.now() - old.at < 86_400_000 && old.songs.length === songs.length && songs.every(id => old.songs.includes(id))) return;
    keeping = true;
    void ask("reserve", { songs }).then(answer => {
      const sets = readKept(answer.sets);
      if (sets.length) io.write("kept", { at: Date.now(), who, songs, sets } satisfies Kept);
    }).catch(() => undefined).finally(() => { keeping = false; });
  }

  /** A set from the reserve: what was asked for, else something other than what is on, the longest unused first. */
  function fromReserve(why: HostWhy, wish: string | undefined, not: Set<string>): HostSet<S> | undefined {
    const downloads = new Map(now!.downloads.map(song => [song.id, song])), kept = io.read<Kept>("kept");
    const asked = wish === undefined ? "" : spaced(wish), on = playing()?.set.name;
    const choice = (kept?.sets ?? []).map(set => ({ set, songs: set.songs.flatMap(id => downloads.get(id) ?? []) }))
      .filter(({ set, songs }) => songs.length && (!asked || set.fits.some(word => asked.includes(spaced(word)))))
      .map(item => ({ ...item, again: item.songs.filter(({ id }) => not.has(id)).length / item.songs.length }))
      // Playing a few again beats silence, but not while there are others.
      .sort((a, b) => a.again - b.again || Number(a.set.name === on) - Number(b.set.name === on) || (a.set.used ?? 0) - (b.set.used ?? 0));
    const best = choice[0];
    if (best && best.again < 1) {
      io.write("kept", { ...kept!, sets: kept!.sets.map(set => set === best.set ? { ...set, used: Date.now() } : set) });
      const hour = new Date().getHours();
      const line = best.set.lines.find(line => (!line.why || line.why.includes(why)) && (line.from === undefined || line.to === undefined
        || (line.from <= line.to ? hour >= line.from && hour < line.to : hour >= line.from || hour < line.to)));
      return { id: best.set.id, name: best.set.name, about: best.set.about, writing: false, line: { text: line?.text ?? "" }, songs: best.songs.filter(({ id }) => !not.has(id)) };
    }
    if (asked || !downloads.size) return undefined;
    // This phone has no reserve yet, or has played all of it.
    const rest = [...downloads.values()].filter(({ id }) => !not.has(id)), from = rest.length ? rest : [...downloads.values()].filter(({ id }) => id !== now!.current?.id);
    const songs = from.map(song => ({ song, at: random() })).sort((a, b) => a.at - b.at).slice(0, 5).map(({ song }) => song);
    return songs.length ? { id: `here-${Date.now()}`, name: "", songs, line: { text: "" }, writing: false, about: null } : undefined;
  }

  async function next(why: HostWhy, wish: { text?: string; chip?: string }, not: string[], left: number): Promise<Answer<S>> {
    const on = playing()?.set;
    if (!now!.offline) {
      try {
        const answer = await withHeard(heard => ask("set", { why, ...wish, not, left: Math.round(left / 1000), playing: now!.current?.id, speak: now!.spoken, ...(io.early && { fill: true }),
          on: on && { id: on.id, about: on.about }, ...(heard.length > 0 && { heard }) }));
        const chips = readChips(answer.chips);
        if (chips.length) show({ chips });
        return { set: readSet<S>(answer.set), soon: answer.soon === true, message: text(answer.message, 200) };
      } catch (error) { if (!now!.downloads.length) throw error; }
    }
    const asked = wish.text ?? wish.chip;
    return { set: fromReserve(why, asked, new Set(not)), message: asked ? "Try favorites or discovery while offline." : `Download some songs and the ${io.name} can play them offline.` };
  }

  /** The line is ready at once; a written one may replace it until the set starts. */
  function compose(set: HostSet<S>) {
    const person = view.person;
    const entry: Entry<S> = { set, begun: false, ready: Promise.resolve() };
    const written = !set.writing || now!.offline ? Promise.resolve() : ask("line", { set: set.id, speak: now!.spoken }).then(answer => {
      const line = readLine(answer);
      if (line.text && !entry.begun) set.line = line;
      else if (line.text && io.early) set.line = line;
    }, () => undefined);
    entry.ready = written.then(() => {
      if (person && set.line.text && now!.spoken && (io.early || !entry.begun)) return io.prepare(set.line, person);
    }).catch(() => undefined);
    return { entry, written };
  }
  const after = (ms: number) => new Promise(resolve => setTimeout(resolve, ms));

  function begin(entry: Entry<S>) {
    entry.begun = true;
    planned = planned.filter(other => other === entry || !other.begun);
    early = 0;
    heard.clear();
    const { set } = entry, person = view.person;
    note({ what: "begun", set: set.id, about: set.about, name: set.name, songs: set.songs.map(({ id }) => id), at: Date.now() });
    const say = () => {
      if (!set.line.text) return show({ set: set.name });
      io.write("line", set.line.text);
      show({ set: set.name, line: set.line.text, said: view.said + 1 });
      if (person && now!.spoken) io.speak(set.line, person);
    };
    if (io.early) {
      const mine = token;
      show({ set: set.name });
      void Promise.race([entry.ready, after(SOUND)]).then(() => { if (mine === token && view.active && now?.spoken) say(); });
    } else say();
    tell();
  }

  async function start(entry: Entry<S>) {
    const { jam } = now!, alone = !!io.oneInJam && jam;
    // Songs they added themselves stay in line when the host changes direction.
    const added = view.active && !dry && !jam ? now!.coming.filter(song => !ours(song.id)) : [];
    const mine = token;
    planned = [entry];
    last = undefined;
    tried = 0;
    dry = false;
    starting = Date.now();
    clearTimeout(wake);
    io.hold?.(!alone);
    const going = io.play([...entry.set.songs, ...added]);
    // A Jam's queue is everyone's, so there the host stops after one set.
    show({ active: !alone, busy: false, message: "" });
    if (going && !await going) { if (mine === token) end(); return; }
    if (mine === token) begin(entry);
  }

  async function play(why: HostWhy, wish: { text?: string; chip?: string } = {}) {
    if (!now) return;
    const mine = ++token;
    show({ busy: true, message: "" });
    try {
      if (view.people.length) void meet(); else await meet();
      const { set, soon, message } = await next(why, wish, now.current && (why !== "opening" || !io.early) ? [now.current.id] : [], 0);
      if (mine !== token) return;
      if (set) {
        const { entry, written } = compose(set);
        if (!io.early) await Promise.race([written, after(WRITTEN)]);
        if (mine === token) await start(entry);
        return;
      }
      show({ message: message || "Nothing to play. Try something else." });
      if (!soon) return;
      // The plugin is getting music for them, and the set starts as soon as it is here.
      planned = [];
      last = undefined;
      dry = true;
      show({ active: true });
      again();
    } catch {
      if (mine === token) show({ message: says("couldn’t build this mix. Try again.") });
    } finally {
      if (mine === token) show({ busy: false });
    }
  }

  /** Nothing plays, so no report comes by itself. */
  function again() {
    clearTimeout(wake);
    tried = Date.now();
    retry = SOON;
    wake = setTimeout(() => { tried = 0; void plan(); }, SOON);
  }

  /** Lines up the next set, or starts it when the music has already run out. */
  async function plan() {
    if (planning || !view.active || !now || Date.now() - tried < retry) return;
    const ready = planned.find(entry => !entry.begun);
    if (ready) { if (dry) void start(ready); return; }
    planning = true;
    tried = Date.now();
    const mine = token, left = now.coming.length + 1;
    retry = left > 3 ? 4 * RETRY : RETRY;
    try {
      const { current, coming, time, duration } = now;
      const length = Math.max(0, duration - time) + coming.reduce((sum, song) => sum + (song.duration ?? 0), 0);
      const not = new Set([...planned.flatMap(entry => entry.set.songs), ...coming, ...(current ? [current] : [])].map(song => song.id));
      const { set, soon } = await next("next", {}, [...not].slice(0, 200), dry ? 0 : length);
      if (mine !== token || !view.active) return;
      if (!set) {
        if (soon && dry) again();
        else if (soon) retry = RETRY;
        else if (dry) runOut();
        return;
      }
      tried = 0;
      const { entry } = compose(set);
      if (dry) { void start(entry); return; }
      planned = [...planned, entry];
      await io.enqueue(set.songs);
    } catch { /* The next report tries again. */
      if (dry && mine === token) runOut();
    } finally { planning = false; }
  }

  function end() {
    token++;
    planned = [];
    last = undefined;
    dry = false;
    starting = 0;
    clearTimeout(wake);
    io.hold?.(false);
    tell();
    if (view.active || view.busy) show({ active: false, busy: false, message: "", set: "" });
  }
  function runOut() {
    end();
    show({ message: says("ran out of music. Ask for something else.") });
  }

  /** Likes made during a set. */
  function hearts(before: ReadonlySet<string>, after: ReadonlySet<string>) {
    for (const { set } of planned) for (const { id } of set.songs) {
      if (before.has(id) !== after.has(id)) note({ what: after.has(id) ? "liked" : "unliked", song: id, set: set.id, about: set.about, ms: 0 });
    }
  }

  /** Every report of the player. */
  function observe(report: HostReport<S>) {
    const before = now;
    now = report;
    // A phone that is back online, or has other downloads, renews what it keeps.
    if (met && !report.offline && before && (before.offline || before.downloads !== report.downloads)) { keep(); if (before.offline) tell(); }
    if (!view.active || view.busy) return;
    if (before && before.liked !== report.liked) hearts(before.liked, report.liked);
    const { current, coming } = report;
    if (io.oneInJam && report.jam) return end();
    if (starting) {
      if (!ours(current?.id)) return Date.now() - starting > STARTING ? end() : undefined;
      starting = 0;
    }
    const was = last;
    last = { id: current?.id, index: report.index, time: report.time, duration: report.duration, playing: report.playing, slept: report.slept, alone: !coming.length };
    // Past the last song a player goes back to the first one and waits, or it stays at the end of the last one.
    const ended = !report.playing && !report.failed && !report.slept && !!current;
    const ranOut = ended && (report.over ? !dry : !!was?.playing && !report.time && was.time > 1000 && !report.index && was.alone);
    if (was && (was.id !== current?.id || ranOut)) {
      heard.add(was.id);
      const entry = planned.find(item => has(item, was.id));
      if (entry) {
        const out = heardOut(was);
        note({ what: out ? "out" : "left", song: was.id!, set: entry.set.id, about: entry.set.about, ms: Math.round(was.time) });
        if (out) early = 0;
        else if (was.time < EARLY_MS) early++;
      }
    }
    if (ranOut) { dry = true; tried = 0; }
    if (dry) {
      // They started something themselves while the host was still looking.
      if (was && was.id !== current?.id && report.playing) return end();
      // Nor does music start again once their sleep timer is over.
      if (was && !was.slept && report.slept) return end();
      return void plan();
    }
    // Songs they add themselves play in between; the host ends once none of its own are left.
    if (!ours(current?.id) && !coming.some(song => ours(song.id))) return end();
    // With few songs to choose from, one can be in this set and the next.
    const holders = planned.filter(item => has(item, current?.id));
    const entry = holders.find(item => !item.begun && (holders.length === 1 || heard.has(current?.id))) ?? holders[0];
    if (entry && !entry.begun) { if (!report.slept) begin(entry); }
    else if (entry && early >= 2) {
      early = 0;
      return void play("shift");
    }
    if (io.early || coming.length <= 2) void plan();
  }

  return {
    subscribe(fn: () => void) { listeners.add(fn); return () => { listeners.delete(fn); }; },
    snapshot: () => view,
    observe, end, meet,
    /** Plays what was asked for; without a wish the host picks. */
    ask(wish?: string | { chip: string }) {
      if (wish === undefined) return play(view.active ? "pivot" : "opening");
      return play("request", typeof wish === "string" ? { text: wish.slice(0, 300) } : { chip: wish.chip.slice(0, 120) });
    },
    /** One tap on Home: music, unless the host is already on. A Jam's queue is everyone's, so there they ask for it. */
    open() { if (!view.active && !view.busy && !(io.oneInJam && now?.jam)) void play("opening"); },
    choose(id: string) {
      io.write("who", id);
      show({ person: chosen(view.people) });
      keep();
    },
    /** Words over the start of a set that another plugin plays. */
    async intro(set: { title: string; songs: readonly { title: string; artist: string }[] }) {
      const line = readLine(await ask("mix", { title: set.title, songs: set.songs.slice(0, 40), speak: !!now?.spoken }));
      return line.text ? line : undefined;
    },
    async preview(id: string) {
      const line = readLine(await ask("preview", { who: id }));
      return line.text ? line : undefined;
    },
  };
}
