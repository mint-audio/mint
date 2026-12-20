import type { AudioPlayer, AudioStatus } from "expo-audio";
import type * as Speech from "expo-speech";
import { normalizationGain, smartTransition } from "../../../../web/src/lib/smart-fades.ts";
import type { PlayerAnalysis } from "../../../../web/src/lib/player-analysis";
import type { DspSettings } from "../../../../web/src/lib/player-protocol";
import { defaultDsp, dspSchema } from "../../../../../packages/client/src/playback.ts";
import { inOrder, mixOrder, BRIEF_QUEUE_MS, needsMore, pickNext, setShuffleStyle, shuffleSongs } from "../../../../../packages/client/src/queue.ts";
import { SING_LOOK_MS, SING_WAIT_MS, type SingCopy } from "../../../../../packages/client/src/sing.ts";
import { END_OF_SONG, sleepLeft, sleepTime, sleepVolume } from "../../../../../packages/client/src/sleep.ts";
import type { ShuffleMode } from "../../../../../packages/client/src/sound.ts";
import type { Client, Player, Track } from "../../types";

export const toneSchema = dspSchema.pick({
  enabled: true, preamp: true, bands: true, compressor: true,
  loudnessContour: true, mono: true, limiter: true,
});

export type Tone = ReturnType<typeof toneSchema.parse>;

export type DspPlayer = AudioPlayer & {
  setMintDsp?(json: string): void; setMintVoice?(level: number): void; setMintScreenOn?(on: boolean): void;
  /** Android: the song this player flows into without a gap. It says so with `mintNext` in a report. */
  setMintNext?(source: { uri: string; headers?: Record<string, string> } | null): void;
};

export type Entry = Track & { order: number };

export type Settings = {
  tone: Tone;
  volume: number; speed: number; shuffle: boolean; repeat: number;
  history: boolean; normalize: boolean; targetLufs: number; normalizeMode: DspSettings["normalizeMode"];
  shuffleMode: ShuffleMode;
  crossfade: number; fadeMode: "off" | "fixed" | "smart"; albumSafe: boolean; spoken: boolean;
  /** Similar songs carry on when the queue runs out. */
  autoplay: boolean;
};

export type Saved = Settings & { queue: Entry[]; index: number; position: number };

/** The headphones, speaker or car the music comes out of. */
export type Output = { id: string; name: string };

export type State = Saved & { playing: boolean; duration: number; loading: boolean; failed?: boolean; transition?: string;
  /** UTC milliseconds, END_OF_SONG, or null for no sleep timer. `slept`: a timer stopped the music, so only the listener starts it again. */
  sleepAt?: number | null; slept?: boolean;
  /** How much of the singer to keep, in percent. Only set in Sing mode, and never saved. */
  sing?: number;
  /** In Sing mode: the song plays with the singer on channels of their own, or the server is making that copy. */
  singCopy?: "waiting" | "working" | "ready";
  /** Missing for the phone's own speaker, or where the phone can't tell. `tone` is the sound remembered for it. */
  output?: Output;
  /** When `position` was true, in this phone's time. Not set until the song is heard. */
  at?: number;
  /** The song that was on in the queue before this one, which `goBack` returns to. */
  earlier?: Track };

export type Voice = { language: string; rate: number; pitch: number; /** Where the server has this line as sound. */ sound?: string };

export type Announcement = {
  text: string; voice: Voice; started: boolean; duck: boolean;
  cancel?: () => void; player?: AudioPlayer;
};

/** The next song, loaded early: in a second player, or `lined` up in the one that is playing. */
export type Standby = { apart?: string; player?: AudioPlayer; lined?: boolean; skip: number; seeking?: boolean; failed?: boolean };

export type NativePlayer = Player & State & {
  transfer(tracks: Track[], index: number, position: number, playing: boolean): void;
  /** Swaps the queue around the current song without interrupting it. */
  replace(tracks: Track[], index: number): void;
  configure(settings: Partial<Settings>): void;
  select(index: number): void;
  move(index: number, to: number): void;
  remove(index: number): void;
  clear(): void;
  /**
   * Plays along with a Jam, which decides the order and the pace: repeat, crossfade and speed wait until `follow(null)`.
   * Another of your devices can lead instead; then `history` is false, because that device keeps it.
   * Without a start, the first song is the one already playing and only the songs after it change.
   */
  follow(tracks: Track[] | null, start?: { position: number; playing: boolean }, history?: boolean): void;
  /** A slightly different speed, to stay in step while following. */
  bend(rate: number): void;
  /** Drops everything after the current song at once; null when the listener may not. Missing where the queue lives on another device. */
  clearUpcoming?: (() => void) | null;
  /** Puts cleared songs back behind the current one. Missing where the queue lives on another device. */
  restore?(tracks: Track[]): void;
  /** Returns to the queue that the last `play` or Jam replaced, where it was. */
  goBack(): void;
  /** Set when some songs in a shared queue are not the listener's to move or remove. */
  mayEdit?(index: number): boolean;
  /** Minutes, END_OF_SONG, or 0 for off. Missing when the other device can't have a sleep timer. */
  sleep?(choice: number): void;
  sleepUntil(at: number | null): void;
  announce(text: string, voice: Voice): void;
  stopVoice(): void;
  singAt(voice: number | undefined): void;
  screenOn(on: boolean): void;
  /** Another device's song takes the lock screen; `false` gives it back to this phone's. */
  lendLockScreen?(on: boolean): void;
  /** Set while another device is playing: this player then shows and controls that device. */
  device?: { id: string; name: string };
  /** Songs left after the current one, when `queue` holds only part of them. */
  queueLeft?: number;
  /** Why the other device's queue is not shown yet. */
  queueStatus?: "loading" | "failed";
  /** Shows a dragged position on every other device; null when the drag ends. */
  preview?(seconds: number | null): void;
};

export type Analysis = PlayerAnalysis;

export const analysis = (client: Client, id: string) =>
  client.request<{ result: Analysis | null }>(`/api/player/analysis/${encodeURIComponent(id)}`);

export const defaults: Saved = {
  tone: toneSchema.parse(defaultDsp),
  queue: [], index: 0, position: 0, volume: 100, speed: 1, shuffle: false,
  repeat: 0, history: true, normalize: false, targetLufs: -16, normalizeMode: "auto", shuffleMode: "spread",
  crossfade: 5, fadeMode: "off", albumSafe: true, spoken: true, autoplay: true,
};

/** How long a change waits to be saved, together with any that follow it. */
const SAVE_MS = 300;

/** Android reports a song it gave up on as "idle", without saying why. */
const dead = (status: AudioStatus) => ["idle", "failed", "error"].includes(status.playbackState);

export const duration = (track?: Track) => (track?.duration ?? 0) / 1000;

export const clamp = (value: number, max: number) => Number.isFinite(value) ? Math.max(0, Math.min(max, value)) : 0;

// One native player carries on from song to song, so the lock screen stays up through a skip; a
// crossfade hands over to a second one. Late source resolutions, seeks and finish events must not
// affect the next occurrence, even if it has the same track ID: each selection has its own generation.
// `quiet` trouble doesn't stop the music: the server hears about it, the listener doesn't.
export function createTransport(client: Client, notify: (text: string, quiet?: boolean) => void,
  create: (source: Awaited<ReturnType<Client["audio"]>>) => AudioPlayer, uuid: () => string,
  speech?: Pick<typeof Speech, "speak" | "stop">, lockScreenAvailable = true,
  /** A lock screen button; returns false to leave it to this player. */
  onRemote?: (command: string) => boolean,
  /** Plays songs instead of this phone while a speaker is connected. */
  speaker?: () => ((track: Track) => Promise<AudioPlayer>) | undefined,
  readOutput?: () => Output | undefined) {
  const key = `player:${client.server}:${client.user.id}`;
  const saved = { ...defaults, ...client.read<Saved>(key), queue: client.read<Entry[]>(`${key}:queue`) ?? [] };
  saved.tone = toneSchema.safeParse(saved.tone).data ?? defaults.tone;
  setShuffleStyle(saved.shuffleMode);
  if (!saved.queue[saved.index]) { saved.index = 0; saved.position = 0; }
  // A sound for each output by id; "" is the phone's own, which also goes for any output without one.
  const sounds = client.read<Record<string, Tone>>(`${key}:sounds`) ?? { "": saved.tone };
  const soundFor = (output?: Output) => toneSchema.safeParse(sounds[output?.id ?? ""] ?? sounds[""]).data ?? defaults.tone;
  const output = readOutput?.();
  let state: State = { ...saved, output, tone: soundFor(output), playing: false, loading: false, duration: duration(saved.queue[saved.index]) };
  // `lists` counts the queues played, so an answer about an older one is dropped.
  let lists = 0, generation = 0, lastSaved = 0, following = false, recorded = true, pace = 1, awake = false;
  let seeking: { position: number; until: number } | undefined;
  let announcement: Announcement | undefined;
  let speechTimeout: ReturnType<typeof setTimeout> | undefined;
  const measurements = new Map<string, Analysis | null>();
  const pending = new Set<string>();
  let standby: Standby | undefined;
  /** The song that plays from its copy with the singer apart. */
  let apart: string | undefined;
  /** `holding` waits, paused, for its copy; the listener didn't want to wait for `hurried`. */
  let holding: Entry | undefined, hurried: Entry | undefined;
  let lookAgainAt = 0, swapping: AudioPlayer | undefined;
  let fade: { tail: AudioPlayer; timer: ReturnType<typeof setInterval>; fraction: number; volume: number } | undefined;
  let native: AudioPlayer | undefined;
  let listener: { remove(): void } | undefined;
  let timeout: ReturnType<typeof setTimeout> | undefined;
  let sleepTimer: ReturnType<typeof setTimeout> | undefined;
  let episode: { start: string; ms: number; last: number } | undefined;
  // Trouble since a song last played properly. `automatic`: the listener didn't pick this very song.
  let retried = false, failures = 0, automatic = false, startedAt = 0;
  let origin: { entry: Entry; position: number } | undefined;
  const tried = new Set<Entry>();
  let aside: Pick<Saved, "queue" | "index" | "position" | "shuffle"> | undefined, queueSince = 0;
  /** The queue came from a Jam or another device, so it is never one to go back to. */
  let borrowed = false;
  /** This phone's own volume, kept while a speaker plays. */
  let ownVolume: number | undefined;
  const onHold = new Set<string>();
  let findings = 0, findAgainAt = 0;
  let prepared = "", prepareAgainAt = 0;
  const subscribers = new Set<() => void>();
  const current = () => state.queue[state.index];
  const upcoming = () => state.queue[state.index + 1] ?? (state.repeat === 2 ? state.queue[0] : undefined);

  let unsavedQueue = false, unsavedSounds = false, saving: ReturnType<typeof setTimeout> | undefined, telling: ReturnType<typeof setTimeout> | undefined;
  const tell = () => { clearTimeout(telling); telling = undefined; subscribers.forEach(fn => fn()); };
  function persist() {
    clearTimeout(saving);
    saving = undefined;
    const { playing, duration, loading, failed, sleepAt, slept, transition, sing, singCopy, earlier, output, at, queue, ...data } = state;
    if (unsavedQueue) client.write(`${key}:queue`, queue);
    unsavedQueue = false;
    if (unsavedSounds) client.write(`${key}:sounds`, sounds);
    unsavedSounds = false;
    client.write(key, { ...data, volume: ownVolume ?? data.volume });
    lastSaved = Date.now();
  }

  function update(fields: Partial<State>, save = true) {
    const queueChanged = fields.queue !== undefined && fields.queue !== state.queue;
    const next = upcoming();
    state = { ...state, ...fields };
    if (queueChanged && upcoming()?.id !== next?.id) cancelStandby();
    unsavedQueue ||= queueChanged;
    if (Date.now() - lastSaved >= 5000 && !save) persist();
    // A tap is answered first; writing a long queue takes a moment.
    else if (save) saving ??= setTimeout(persist, SAVE_MS);
    tell();
    void carryOn();
  }

  const runsOut = () => state.autoplay && !onHold.size && !following && !client.offline?.() &&
    needsMore({ playing: state.playing, repeat: state.repeat, remaining: state.queue.length - state.index - 1 });

  /** Autoplay. A Jam has its own next song. It lives here, not in a component, so a car with no screen gets it too. */
  async function carryOn() {
    const last = state.queue[state.queue.length - 1];
    if (!last || Date.now() < findAgainAt || !runsOut()) return;
    const mine = ++findings;
    // A lost connection can leave the question unanswered for good, so it may be asked again.
    findAgainAt = Date.now() + 30000;
    let found: Track[] = [];
    try {
      // Not client.request(), which would keep every one of these lists on the phone.
      const response = await client.fetch(`/api/music/discover?mode=radio&limit=50&seed=${encodeURIComponent(last.id)}`);
      if (!response.ok) throw new Error();
      const mix = await response.json() as { items: { item: Track }[] };
      found = pickNext(mix.items.map(row => row.item), state.queue, 3);
    } catch { /* Nobody asked for these songs; they are looked for again later. */ }
    if (mine !== findings) return;
    findAgainAt = 0;
    // Something else may have been picked while these were looked up.
    if (state.queue[state.queue.length - 1] !== last) return void carryOn();
    if (!found.length) findAgainAt = Date.now() + 30000;
    else if (runsOut()) {
      update({ queue: [...state.queue, ...found.map((track, i) => ({ ...track, order: state.queue.length + i }))] });
      measure();
    }
  }

  function holdAutoplay(on: boolean, by = "imports") {
    if (on) onHold.add(by); else onHold.delete(by);
    if (!on) void carryOn();
  }

  /** Once this song is well under way, brings the next two to the phone, so they start at once, also without a signal. */
  function prepare() {
    if (ownVolume !== undefined) return;
    const { queue, index, repeat } = state, songs: Track[] = [];
    if (repeat !== 1) for (let i = index + 1; i <= index + 2; i++) {
      const track = queue[repeat === 2 ? i % queue.length : i];
      if (track && track !== current()) songs.push(track);
    }
    const key = [current(), ...songs].map(track => track.id).join();
    if (key === prepared && Date.now() < prepareAgainAt) return;
    prepared = key;
    prepareAgainAt = Date.now() + 30000;
    client.prepare?.(songs, current());
  }

  function flush() {
    const play = episode;
    episode = undefined;
    if (!play || play.ms < 1000 || !current()) return;
    void client.request("/api/music/history", "POST", {
      eventId: uuid(), trackId: current().id, listenedMs: Math.round(play.ms),
      startedAt: play.start, completed: state.duration > 0 && play.ms >= state.duration * 1000 * .8,
    }).catch(() => notify("This play couldn’t be saved to history.", true));
  }

  /** Ends the current song. `keep` silences the player instead of removing it, ready for the next song. */
  function release(keep = false) {
    generation++;
    holding = undefined;
    seeking = undefined;
    stopVoice();
    cancelStandby();
    finishFade();
    clearTimeout(timeout);
    listener?.remove();
    listener = undefined;
    flush();
    if (keep && ownVolume === undefined) {
      if (native) native.volume = 0;
      return;
    }
    if (awake) (native as DspPlayer | undefined)?.setMintScreenOn?.(false);
    native?.pause();
    if (lockScreenAvailable) native?.clearLockScreenControls();
    native?.release();
    native = undefined;
  }

  function stopVoice() {
    const line = announcement;
    if (!line) return;
    announcement = undefined;
    clearTimeout(speechTimeout);
    line.cancel?.();
    volume();
  }

  function speakLocal(line: Announcement) {
    if (announcement !== line) return;
    if (!speech) return stopVoice();
    function done() {
      if (line !== announcement) return;
      line.cancel = undefined;
      stopVoice();
    }
    line.cancel = () => { void speech?.stop().catch(() => {}); };
    speechTimeout = setTimeout(stopVoice, 30000);
    try {
      speech.speak(line.text, {
        language: line.voice.language, rate: line.voice.rate, pitch: line.voice.pitch,
        volume: state.volume / 100, useApplicationAudioSession: true,
        onStart: () => { line.duck = true; volume(); }, onDone: done, onStopped: done, onError: done,
      });
    } catch { done(); }
  }

  async function speakServer(line: Announcement, path: string) {
    let file: Awaited<ReturnType<Client["speech"]>>;
    try { file = await client.speech(path); }
    catch { return speakLocal(line); }
    // The download may complete after a skip, replacement or logout.
    function dispose() {
      try { file.dispose(); } catch { /* The account cache may already be gone. */ }
    }
    if (line !== announcement) return dispose();
    let subscription: { remove(): void } | undefined;
    line.cancel = () => {
      subscription?.remove();
      line.player?.release();
      line.player = undefined;
      dispose();
    };
    function fallback() {
      if (line !== announcement) return;
      clearTimeout(speechTimeout);
      line.cancel?.();
      line.cancel = undefined;
      line.duck = false;
      volume();
      speakLocal(line);
    }
    try {
      const player = line.player = create({ uri: file.uri });
      player.volume = state.volume / 100;
      speechTimeout = setTimeout(fallback, 5000);
      subscription = player.addListener("playbackStatusUpdate", status => {
        if (line !== announcement || player !== line.player) return;
        if (status.didJustFinish) return stopVoice();
        if (status.playbackState === "failed" || status.playbackState === "error") return fallback();
        if (status.playing && !status.isBuffering && !line.duck) {
          clearTimeout(speechTimeout);
          speechTimeout = setTimeout(stopVoice, 60000);
          line.duck = true;
          volume();
        }
      });
      player.play();
    } catch { fallback(); }
  }

  function speak() {
    const line = announcement;
    if (!line || line.started || !state.playing || state.loading) return;
    line.started = true;
    if (line.voice.sound) void speakServer(line, line.voice.sound);
    else speakLocal(line);
  }

  function announce(text: string, voice: Voice) {
    if (!state.spoken || !state.playing || ownVolume !== undefined) return;
    stopVoice();
    announcement = { text, voice, started: false, duck: false };
    speak();
  }

  function gain(track: Entry) {
    if (!state.normalize) return 1;
    const { queue, index, shuffle } = state, at = queue.indexOf(track, index);
    const album = !shuffle && track.albumId && [queue[at - 1], queue[at + 1]].some(song => song?.albumId === track.albumId);
    const db = normalizationGain(measurements.get(track.id), state.targetLufs, { mode: state.normalizeMode, sameAlbumSequence: !!album });
    // Expo's gain ceiling is unity. Respect peak headroom without boosting quiet songs.
    return Number.isFinite(db) ? Math.min(1, 10 ** (db / 20)) : 1;
  }

  function volume() {
    if (!native) return;
    if (ownVolume !== undefined) { native.volume = state.volume / 100; return; }
    const level = state.volume / 100 * sleepVolume(state.sleepAt) * (announcement?.duck ? .24 : 1);
    const angle = (fade?.fraction ?? 1) * Math.PI / 2;
    native.volume = level * gain(current()) * Math.sin(angle);
    if (fade) fade.tail.volume = level * fade.volume * Math.cos(angle);
  }

  function applyDsp(player?: DspPlayer) {
    try {
      player?.setMintDsp?.(JSON.stringify({
        ...state.tone, fading: state.fadeMode !== "off" && state.crossfade > 0,
      }));
      player?.setMintVoice?.((state.sing ?? 100) / 100);
    } catch {
      notify("Sound adjustments couldn’t be applied. Playback will continue.", true);
    }
  }

  function applySound() {
    for (const player of [native, standby?.player, fade?.tail]) applyDsp(player);
  }

  /** Headphones, a speaker or the car came or went: their own sound comes with them. */
  function checkOutput() {
    const output = readOutput?.();
    if (output?.id === state.output?.id) return;
    const before = JSON.stringify(state.tone), tone = soundFor(output);
    update({ output, tone });
    if (JSON.stringify(tone) !== before) applySound();
  }

  function singAt(voice: number | undefined) {
    const began = state.sing === undefined, level = voice === undefined ? undefined : clamp(voice, 100);
    // Dragging only moves the sound; the app hears where the finger ended up.
    if (!began && level !== undefined) {
      state = { ...state, sing: level };
      clearTimeout(telling);
      telling = setTimeout(tell, 200);
    } else update({ sing: level, ...(voice === undefined ? { singCopy: undefined } : apart === current()?.id && { singCopy: "ready" as const }) }, false);
    if (voice === undefined) {
      hurried = undefined;
      if (holding) { holding = undefined; native?.play(); update({ playing: true }); }
    }
    if (began) { lookAgainAt = 0; void lookForCopy(); }
    for (const player of [native, standby?.player, fade?.tail]) (player as DspPlayer | undefined)?.setMintVoice?.((state.sing ?? 100) / 100);
  }

  /** The song to play: in Sing mode the copy with the singer apart, if the server has it. `apart` says which it is. */
  async function sourceOf(track: Track, again?: boolean) {
    if (state.sing !== undefined && !again && client.sing && await client.sing.want(track.id) === "ready") {
      return { source: client.sing.source(track.id), apart: track.id };
    }
    return { source: await client.audio(track, again), apart: undefined };
  }

  /** While Sing is on: moves to the copy of this song once it is there, and has the next one made in time. */
  async function lookForCopy() {
    const track = current(), copies = client.sing;
    if (state.sing === undefined || !copies || !track || state.loading || swapping || fade || ownVolume !== undefined || Date.now() < lookAgainAt) return;
    lookAgainAt = Date.now() + SING_LOOK_MS;
    if (apart !== track.id) {
      const found = await copies.want(track.id);
      if (track !== current() || state.sing === undefined) return;
      const working = found === "working" || found === "available";
      // The Sing screen keeps the phone awake. Anywhere else nobody would see why it is quiet, and timers may sleep.
      if (working && awake && state.playing && !state.loading && !fade && !following && hurried !== track) return void hold(track);
      if ((state.singCopy === "working") !== working) update({ singCopy: working ? "working" : undefined }, false);
      if (found === "ready") return swap(track);
      if (working) return;
    }
    const next = upcoming();
    if (next) await copies.want(next.id);
  }

  /** Keeps the song where it is until its copy is there, then carries on with that. */
  async function hold(track: Entry) {
    const token = generation, since = Date.now();
    holding = track;
    native?.pause();
    update({ playing: false, at: undefined, singCopy: "waiting" });
    let found: SingCopy = "working";
    while (found === "working" || found === "available") {
      await new Promise(done => setTimeout(done, SING_LOOK_MS / 2));
      if (holding !== track || token !== generation) return;
      // Play was pressed outside Mint, or it takes too long.
      if (state.playing || Date.now() - since > SING_WAIT_MS) { if (!state.playing) toggle(); return hurry(); }
      found = await client.sing!.want(track.id);
      if (holding !== track || token !== generation) return;
    }
    holding = undefined;
    if (found !== "ready") { update({ singCopy: undefined }, false); return toggle(); }
    // Still the same listen.
    const play = episode;
    episode = undefined;
    release(true);
    episode = play;
    void load();
  }

  function hurry() {
    if (!holding) return;
    hurried = holding;
    holding = undefined;
    update({ singCopy: "working" }, false);
  }

  /** Carries on with the copy in a second player, at the same moment of the song. */
  async function swap(track: Entry) {
    const token = generation, from = native;
    if (!from || !state.playing || state.loading || following || state.duration - state.position < 20) return;
    const player = swapping = create(client.sing!.source(track.id));
    const stale = () => token !== generation || !state.playing || fade !== undefined || swapping !== player;
    const wait = (ms: number) => new Promise(done => setTimeout(done, ms));
    try {
      applyDsp(player);
      player.volume = 0;
      for (let tries = 0; !player.isLoaded; tries++) {
        if (stale()) return;
        if (tries > 100) throw new Error("The copy didn’t load.");
        await wait(100);
      }
      // A little ahead, so it is ready by the time the song gets there.
      const at = from.currentTime + 2 * state.speed;
      await player.seekTo(at);
      while (!stale() && player.isBuffering && from.currentTime < at) await wait(30);
      await wait((at - from.currentTime) / state.speed * 1000);
      // A late or a moved song: the next look tries again.
      if (stale() || Math.abs(from.currentTime - at) > .4) return;
      cancelStandby();
      swapping = undefined;
      crossfade(player, track, at, .15, track.id);
    } catch { client.sing!.forget(track.id); }
    finally {
      if (swapping === player) swapping = undefined;
      if (native !== player) player.release();
    }
  }

  /** Keeps the screen awake. Only a player can ask the phone, so a song still loading asks once it has one. */
  function screenOn(on: boolean) {
    awake = on;
    (native as DspPlayer | undefined)?.setMintScreenOn?.(on);
  }

  function adjust() {
    if (!native) return;
    if (announcement?.player) announcement.player.volume = state.volume / 100;
    volume();
    native.shouldCorrectPitch = true;
    native.setPlaybackRate(following ? pace : state.speed);
  }

  function measure() {
    if (!native || (!state.normalize && state.fadeMode !== "smart")) return;
    const candidates = [current(), upcoming()];
    for (const id of measurements.keys()) if (!candidates.some(t => t?.id === id)) measurements.delete(id);
    for (const track of candidates) {
      if (!track || measurements.has(track.id) || pending.has(track.id)) continue;
      pending.add(track.id);
      void analysis(client, track.id).then(data => data.result, () => null).then(result => {
        pending.delete(track.id);
        if (!native || (current().id !== track.id && upcoming()?.id !== track.id)) return;
        measurements.set(track.id, result);
        volume();
      });
    }
  }

  const remoteBound = new WeakSet<AudioPlayer>();
  function lockScreen(player: AudioPlayer, track: Track) {
    if (!lockScreenAvailable) return;
    if (onRemote && !remoteBound.has(player)) {
      remoteBound.add(player);
      // Lock screen and widget buttons, and headphones or car disconnected (plugins/withMintRemote.js).
      (player as unknown as { addListener?(name: string, fn: (event: { command?: string }) => void): void })
        .addListener?.("mintRemote", event => {
          if (event.command === "output") return checkOutput();
          if (onRemote(event.command ?? "")) return;
          if (event.command === "next") advance(false);
          else if (event.command === "previous") previous();
          else if (event.command === "pause") { if (state.playing) toggle(); }
          else if (event.command === "toggle") toggle();
        });
    }
    try {
      player.setActiveForLockScreen(true, {
        title: track.title, artist: track.artist, albumTitle: track.album,
        artworkUrl: track.thumb ? client.url(track.thumb) : undefined,
      }, { showSeekBackward: true, showSeekForward: true });
    } catch { notify("Lock screen controls aren’t available.", true); }
  }

  function lendLockScreen(on: boolean) {
    if (!native || !lockScreenAvailable) return;
    if (on) native.clearLockScreenControls();
    else lockScreen(native, current());
  }

  function cancelStandby() {
    if (standby?.lined) (native as DspPlayer | undefined)?.setMintNext?.(null);
    standby?.player?.release();
    standby = undefined;
  }

  function finishFade() {
    if (!fade) return;
    clearInterval(fade.timer);
    fade.tail.release();
    fade = undefined;
    volume();
  }

  /** Hands over to the next song's own player; with no seconds to blend, at once. */
  function crossfade(player: AudioPlayer, track: Entry, start: number, seconds: number, copy?: string) {
    if (!native) return;
    // Moving to a copy of the song that is on is still the same listen.
    const tail = native, outgoingGain = gain(current()), same = track === current();
    apart = copy;
    if (!seconds) player.volume = state.volume / 100 * sleepVolume(state.sleepAt) * gain(track);
    player.shouldCorrectPitch = true;
    player.setPlaybackRate(state.speed);
    player.play();
    standby = undefined;
    if (!same) stopVoice();
    listener?.remove();
    if (!same) flush();
    native = player;
    const token = ++generation;
    if (!same) {
      automatic = true;
      startedAt = start;
    }
    if (awake) screenOn(true);
    if (seconds) {
      const started = Date.now(), ms = 1000 * seconds / state.speed;
      const timer = setInterval(() => {
        if (!fade || token !== generation) return;
        fade.fraction = clamp((Date.now() - started) / ms, 1);
        if (fade.fraction >= 1) finishFade();
        else volume();
      }, 40);
      fade = { tail, timer, volume: outgoingGain, fraction: 0 };
    }
    update({ index: state.queue.indexOf(track), position: start, at: undefined, duration: player.duration || duration(track), singCopy: copy && state.sing !== undefined ? "ready" : undefined });
    lockScreen(player, track);
    listener = player.addListener("playbackStatusUpdate", status => {
      if (token !== generation) return;
      if (dead(status)) return fail(token, true, status.playbackState === "idle");
      progress(status);
    });
    if (!seconds) tail.release();
    measure();
  }

  /** The player ran straight into the song that was lined up. */
  function flowed() {
    const track = upcoming();
    // The queue changed at the very last moment, so this is not the song to play.
    if (!native || !track || !standby?.lined) return advance(true);
    apart = standby.apart;
    standby = undefined;
    seeking = undefined;
    stopVoice();
    flush();
    settle();
    automatic = true;
    startedAt = 0;
    update({ index: state.queue.indexOf(track), position: 0, at: undefined, duration: duration(track), transition: undefined, singCopy: apart && state.sing !== undefined ? "ready" : undefined });
    lockScreen(native, track);
    adjust();
    measure();
  }

  function transition() {
    const track = upcoming();
    if (!track || track === current() || !state.duration || !state.playing || fade || following || ownVolume !== undefined ||
        state.repeat === 1 || state.sleepAt === END_OF_SONG || standby?.failed) return;
    const plan = smartTransition({
      from: { ...current(), type: "track" }, to: { ...track, type: "track" },
      outgoing: measurements.get(current().id), incoming: measurements.get(track.id),
      // The shared planner reads only these three DSP fields.
      settings: { crossfade: state.crossfade, fadeMode: state.fadeMode, albumSafe: state.albumSafe } as DspSettings,
      shuffled: state.shuffle, outgoingDuration: state.duration,
    });
    if (state.transition !== plan.reason) update({ transition: plan.reason }, false);
    const remaining = plan.endAt - state.position;
    if (remaining > plan.seconds + 15) return;
    if (!standby) {
      // It may be the next song that broke this one's ending.
      if (!plan.seconds && retried) return;
      const slot: Standby = { skip: 0 };
      standby = slot;
      void sourceOf(track).then(({ source, apart }) => {
        if (standby !== slot) return;
        slot.apart = apart;
        const player = native as DspPlayer;
        if (!plan.seconds && player.setMintNext) {
          player.setMintNext(source);
          slot.lined = true;
          return;
        }
        slot.player = create(source);
        applyDsp(slot.player);
        slot.player.volume = 0;
      }).catch(() => { slot.failed = true; });
      return;
    }
    if (!plan.seconds) return;
    const slot = standby, player = slot.player;
    if (!player?.isLoaded || slot.seeking) return;
    if (slot.skip !== plan.skipIntro) {
      slot.seeking = true;
      void player.seekTo(plan.skipIntro).then(() => {
        slot.skip = plan.skipIntro;
        slot.seeking = false;
      }, () => { slot.failed = true; });
      return;
    }
    if (remaining > plan.seconds) return;
    const seconds = Math.min(plan.seconds, Math.max(.1, remaining), (player.duration || plan.seconds * 2) / 2);
    crossfade(player, track, slot.skip, seconds, slot.apart);
  }

  function settle() {
    retried = false;
    failures = 0;
    origin = undefined;
    tried.clear();
  }

  /**
   * A song broke: try it once more from the same spot, then move on. Nothing here waits on a timer, because
   * Android holds those back while the phone is locked. `keep` is false when the native player itself is unusable.
   */
  function fail(token: number, again = true, keep = true) {
    if (generation !== token) return;
    // Paused: Play loads it again from here.
    if (!state.playing) {
      release();
      return update({ loading: false });
    }
    if (apart) client.sing?.forget(apart);
    if (again && !retried) {
      retried = true;
      // Still the same listen, so it must not reach history twice.
      const play = episode;
      episode = undefined;
      release(keep);
      episode = play;
      return void load();
    }
    failures++;
    const text = `Couldn’t play ${current().title}.`;
    if (pass()) notify(`${text} Skipped.`);
    else stop(failures < 3 ? text : "Playback stopped. Check your connection and press Play to try again.");
  }

  /** Starts the next song that may still play; offline, the next one on this phone. */
  function pass() {
    // A Jam moves on when its song is over, not when this phone can't play it.
    if (following) return false;
    origin ??= { entry: current(), position: state.position };
    tried.add(current());
    if (failures >= 3) return false;
    const saved = client.offline?.() ? new Set((client.read<Track[]>("downloads") ?? []).map(track => track.id)) : undefined;
    const size = state.queue.length, end = state.repeat === 2 ? state.index + size : size;
    for (let i = state.index + 1; i < end; i++) {
      const entry = state.queue[i % size];
      if (tried.has(entry) || (saved && !saved.has(entry.id) && !client.prepared?.(entry))) continue;
      retried = false;
      automatic = true;
      open(i % size);
      return true;
    }
    return false;
  }

  /** Stops on the song where the trouble began, so Play carries on from there. */
  function stop(text: string) {
    release();
    const index = origin ? state.queue.indexOf(origin.entry) : -1;
    update({ playing: false, loading: false, failed: true,
      ...(origin && index >= 0 && { index, position: origin.position, duration: duration(origin.entry) }) });
    settle();
    notify(text);
  }

  function progress(status: AudioStatus & { mintNext?: boolean }) {
    if (status.mintNext) return flowed();
    let position = Number.isFinite(status.currentTime) ? status.currentTime : state.position;
    // Until the engine reaches a requested position it still reports the old one, which would snap the bar back.
    if (seeking && Date.now() < seeking.until && Math.abs(position - seeking.position) > 1.5) position = state.position;
    else seeking = undefined;
    const now = Date.now();
    if (episode && state.playing) {
      const elapsed = clamp(now - episode.last, 5000);
      const delta = (position - state.position) * 1000;
      if (delta > 0 && delta <= elapsed * 3 + 1000) episode.ms += Math.min(elapsed, delta);
    }
    if (episode) episode.last = now;
    if (status.playing && state.history && recorded && !status.isBuffering) {
      episode ??= { start: new Date().toISOString(), ms: 0, last: now };
    }
    if (status.didJustFinish) {
      const next = upcoming();
      if (!next || state.repeat === 1 || !standby?.player?.isLoaded || standby.seeking || standby.skip) return advance(true);
      settle();
      return crossfade(standby.player, next, 0, 0, standby.apart);
    }
    if (status.isBuffering) return;
    const left = sleepLeft(state.sleepAt, now);
    if (left <= 0) return stopForSleep();
    if (sleepVolume(state.sleepAt, now) < 1 && ownVolume === undefined) volume();
    if (!status.playing) { finishFade(); stopVoice(); }
    if (status.playing && position - startedAt > 3) { settle(); automatic = true; }
    update({ position, at: seeking ? undefined : now, duration: status.duration > 0 ? status.duration : state.duration,
      playing: status.playing, ...(status.playing && { slept: undefined }) }, status.playing !== state.playing);
    if (status.playing && position - startedAt > 10) prepare();
    if (status.playing) void lookForCopy();
    try { transition(); } catch {
      cancelStandby();
      standby = { skip: 0, failed: true };
      update({ transition: "Crossfade unavailable · playing normally" }, false);
    }
  }

  async function load() {
    const token = generation, track = current(), held = native;
    checkOutput();
    update({ playing: true, loading: true, failed: undefined, slept: undefined });
    startedAt = state.position;
    timeout = setTimeout(() => fail(token, false), 30000);
    try {
      // The lock screen shows the new song at once, like the rest of Mint.
      if (held) lockScreen(held, track);
      let source: Awaited<ReturnType<Client["audio"]>> | undefined, copy: string | undefined, far: AudioPlayer | undefined;
      const send = speaker?.();
      try {
        if (send) far = await send(track);
        else ({ source, apart: copy } = await sourceOf(track, retried));
      } catch (error) {
        // Not a broken song but one that can't be had now, such as one that isn't downloaded while offline.
        if (token === generation && !(automatic && state.playing && pass())) {
          stop(error instanceof Error ? error.message : "This song isn’t available right now.");
        }
        return;
      }
      if (token !== generation) return;
      apart = copy;
      if (held && source) held.replace(source);
      const player = native = far ?? held ?? create(source!);
      applyDsp(player);
      if (awake) screenOn(true);
      // Buffering as "playing" keeps the pause button on the lock screen. A start further in stays silent until the seek.
      if (held && state.playing) {
        if (!state.position) adjust();
        player.play();
      }
      // A browser's player says nothing more about the last song, and a kept file may load before its first word.
      const clean = !held || "media" in held;
      let starting = false, fresh = clean || player.isLoaded, begun = clean;
      async function ready() {
        starting = true;
        try {
          if (state.position > 0) await player.seekTo(state.position);
          if (token !== generation) return;
          adjust();
          if (!held) {
            lockScreen(player, track);
            if (state.playing) player.play();
          }
          clearTimeout(timeout);
          // It may have been paused from the lock screen while it loaded.
          update({ loading: false, playing: state.playing && !(held && player.paused), singCopy: apart && state.sing !== undefined ? "ready" : undefined });
          measure();
          speak();
          if (state.sing !== undefined) { lookAgainAt = 0; void lookForCopy(); }
        } catch { fail(token); }
      }
      listener = player.addListener("playbackStatusUpdate", status => {
        if (generation !== token) return;
        // The last song's final reports can still arrive after the swap.
        fresh ||= status.isBuffering || !status.isLoaded;
        if (!fresh) return;
        // A reused player can still report the last failure before it starts on this song.
        begun ||= status.isBuffering || status.isLoaded;
        if (dead(status) && (begun || status.playbackState !== "idle")) return fail(token, true, status.playbackState === "idle");
        if (status.isLoaded && player.isLoaded && !starting) void ready();
        else if (!state.loading) progress(status);
      });
      if (player.isLoaded && !starting) void ready();
    } catch { fail(token); }
  }

  /** Plays the song the listener picked. */
  function select(index: number, position = 0, playing = true, queue = state.queue) {
    settle();
    automatic = false;
    open(index, position, playing, queue);
  }

  function open(index: number, position = 0, playing = true, queue = state.queue) {
    if (!queue[index]) return;
    pace = 1;
    release(playing);
    update({ queue, index, position: clamp(position, duration(queue[index]) || Infinity),
      duration: duration(queue[index]), playing: false, loading: false, failed: undefined, transition: undefined, at: undefined });
    if (playing) void load();
  }

  /** Carries on from the same spot on a speaker, at its own volume, or back here without one. */
  function moveOutput(volume?: number, resume = true) {
    const { index, position, playing } = state;
    const here = volume === undefined;
    release();
    if (here) volume = ownVolume ?? state.volume;
    else ownVolume ??= state.volume;
    if (here) ownVolume = undefined;
    update({ volume, playing: false, loading: false });
    if (current()) select(index, position, playing && resume);
  }

  function transfer(tracks: Track[], index: number, position: number, playing: boolean) {
    lists++;
    borrowed = false;
    if (!tracks.length) return clear();
    select(index, position, playing, tracks.map((track, order) => ({ ...track, order })));
  }

  function replace(tracks: Track[], at: number) {
    let index = at;
    const id = current()?.id;
    // The next song may have begun while the new queue was on its way.
    if (tracks[index]?.id !== id) index = tracks.findIndex((track, i) => i > at && track.id === id);
    if (index < 0) return transfer(tracks, at, 0, state.playing);
    update({ queue: tracks.map((track, order) => ({ ...track, order })), index });
  }

  /** Keeps the queue that is about to be replaced; what replaces it tells the screens. */
  function setAside(back = false) {
    const brief = Date.now() - queueSince < BRIEF_QUEUE_MS, own = !!current() && !borrowed, { queue, index, position, shuffle } = state;
    if (back && (brief || !own)) aside = undefined;
    else if (own && !(brief && aside)) aside = { queue, index, position, shuffle };
    queueSince = Date.now();
    borrowed = false;
    state = { ...state, earlier: aside?.queue[aside.index] };
  }

  function goBack() {
    const held = aside;
    if (!held || following) return;
    lists++;
    aside = undefined;
    setAside(true);
    state = { ...state, shuffle: held.shuffle };
    select(held.index, held.position, true, held.queue);
  }

  function bend(rate: number) {
    pace = rate;
    if (following) native?.setPlaybackRate(rate);
  }

  function follow(tracks: Track[] | null, start?: { position: number; playing: boolean }, history = true) {
    if (tracks && !following) setAside();
    following = !!tracks;
    recorded = !tracks || history;
    if (start || !tracks) pace = 1;
    cancelStandby();
    if (tracks && start) transfer(tracks, 0, start.position, start.playing);
    else if (tracks && current()) update({ queue: tracks.map((track, order) => ({ ...track, order })), index: 0 });
    if (tracks) borrowed = true;
    // A new start is adjusted once it is ready; sooner would let the old song be heard.
    if (!tracks) adjust();
  }

  function play(tracks: Track[], index = 0, at = 0, shuffle = state.shuffle, rest?: Promise<Track[] | undefined>) {
    if (!tracks[index]) return;
    lists++;
    setAside();
    if (shuffle !== state.shuffle) state = { ...state, shuffle };
    const queue = tracks.map((track, order) => ({ ...track, order }));
    if (state.shuffle) {
      const [first] = queue.splice(index, 1);
      select(0, at, true, [first, ...shuffleSongs(queue)]);
    } else select(index, at, true, queue);
    if (rest) void join(rest);
  }

  /** The list that plays had only begun to load. Its other songs take their places, unless the queue was changed meanwhile. */
  async function join(rest: Promise<Track[] | undefined>) {
    const list = lists, { queue } = state;
    holdAutoplay(true, "rest");
    try {
      const all = (await rest)?.map((track, order) => ({ ...track, order })), now = current();
      if (!all || !now || list !== lists || queue !== state.queue) return;
      // By its place first: a playlist can have the same song twice.
      const place = all[now.order]?.id === now.id ? now.order : all.findIndex(track => track.id === now.id);
      if (place < 0) return;
      if (!state.shuffle) return update({ queue: all, index: place });
      const heard = state.queue.slice(0, state.index + 1), had = new Set(heard.map(track => track.order));
      update({ queue: [...heard, ...shuffleSongs(all.filter(track => !had.has(track.order)))] });
    } catch { /* The songs that were there play on. */ }
    finally { holdAutoplay(false, "rest"); }
  }

  /** Mixing is a kind of shuffle: turning shuffle off brings the old order back. */
  async function mix(tracks?: Track[]) {
    // It starts playing at once; the order follows a moment later.
    if (tracks) play(tracks, Math.floor(Math.random() * tracks.length), 0, true);
    const list = lists;
    try {
      const ids = await mixOrder(state.queue.slice(state.index), (path, body) => client.request(path, "POST", body));
      if (list !== lists || !current()) return;
      configure({ shuffle: true });
      const { queue, index } = state;
      update({ queue: [...queue.slice(0, index + 1), ...inOrder(queue.slice(index + 1), ids.slice(1))] });
    } catch { notify("Couldn’t mix these songs. Try again."); }
  }

  function advance(ended: boolean) {
    if (!current()) return;
    settle();
    automatic = true;
    // The timer ends with this song: the next one is ready, but waits for Play.
    const asleep = ended && state.sleepAt === END_OF_SONG;
    if (asleep) update({ sleepAt: null, slept: true });
    if (ended && state.repeat === 1 && !following) return open(state.index, 0, !asleep);
    if (state.index + 1 < state.queue.length) return open(state.index + 1, 0, !asleep);
    open(0, 0, state.repeat === 2 && !following && !asleep);
  }

  function toggle() {
    if (!current()) return;
    hurry();
    if (state.loading) {
      const playing = !state.playing;
      if (playing) native?.play();
      else native?.pause();
      update({ playing, slept: undefined });
    } else if (!native) {
      settle();
      automatic = false;
      void load();
    }
    else {
      const playing = !state.playing;
      if (playing) native.play();
      else { finishFade(); stopVoice(); native.pause(); }
      update({ playing, at: undefined, slept: undefined });
    }
  }

  function seek(seconds: number) {
    if (!current()) return;
    const position = clamp(seconds, state.duration || Infinity);
    if (state.loading) return select(state.index, position, state.playing);
    stopVoice();
    finishFade();
    cancelStandby();
    if (native) seeking = { position, until: Date.now() + 5000 };
    startedAt = position;
    update({ position, at: undefined });
    const token = generation;
    void native?.seekTo(position).catch(() => {
      if (token !== generation) return;
      seeking = undefined;
      notify("Couldn’t seek to this position.");
    });
  }

  function previous() {
    if (state.position > 3) return seek(0);
    select(state.index ? state.index - 1 : state.repeat === 2 ? state.queue.length - 1 : 0);
  }

  function configure(settings: Partial<Settings>) {
    let { queue, index } = state;
    if (settings.shuffleMode) setShuffleStyle(settings.shuffleMode);
    if (settings.shuffle !== undefined && settings.shuffle !== state.shuffle && current()) {
      queue = settings.shuffle
        ? [...queue.slice(0, index + 1), ...shuffleSongs(queue.slice(index + 1))]
        : queue.slice().sort((a, b) => a.order - b.order);
      index = queue.indexOf(current());
    }
    if (settings.tone) {
      sounds[state.output?.id ?? ""] = settings.tone;
      unsavedSounds = true;
    }
    if (settings.history === false) episode = undefined;
    if (settings.spoken === false) stopVoice();
    if (settings.shuffle !== undefined || settings.repeat !== undefined || settings.fadeMode !== undefined ||
        settings.crossfade !== undefined || settings.albumSafe !== undefined) {
      cancelStandby();
      finishFade();
    }
    update({ ...settings, queue, index, transition: undefined, volume: clamp(settings.volume ?? state.volume, 100),
      speed: Math.max(0.5, clamp(settings.speed ?? state.speed, 2)) });
    if (settings.tone || settings.fadeMode !== undefined || settings.crossfade !== undefined) applySound();
    adjust();
    measure();
  }

  function enqueue(track: Track, next = false) {
    const queue = state.queue.slice();
    const order = next && current() ? current().order + 1 : queue.length;
    if (next) queue.forEach((item, i) => {
      if (item.order >= order) queue[i] = { ...item, order: item.order + 1 };
    });
    queue.splice(next ? state.index + 1 : queue.length, 0, { ...track, order });
    update({ queue, duration: state.duration || duration(queue[state.index]) });
  }

  /** Goes ahead of anything Autoplay found since the clear. */
  function restore(tracks: Track[]) {
    const queue = state.queue.slice();
    queue.splice(state.index + 1, 0, ...tracks.map((track, i) => ({ ...track, order: queue.length + i })));
    update({ queue: state.shuffle ? queue : queue.map((entry, order) => ({ ...entry, order })) });
  }

  function clear() {
    release();
    update({ queue: [], index: 0, duration: 0, position: 0, playing: false, loading: false });
  }

  function remove(index: number) {
    if (!state.queue[index]) return;
    const removed = state.queue[index].order;
    const queue = state.queue.filter((_, i) => i !== index)
      .map(item => item.order > removed ? { ...item, order: item.order - 1 } : item);
    if (!queue.length) return clear();
    if (index === state.index) return select(Math.min(index, queue.length - 1), 0, state.playing, queue);
    update({ queue, index: index < state.index ? state.index - 1 : state.index });
  }

  function clearUpcoming() {
    const kept = state.queue.slice(0, state.index + 1);
    const orders = kept.map(item => item.order).sort((a, b) => a - b);
    const places = new Map(orders.map((order, place) => [order, place]));
    update({ queue: kept.map(item => ({ ...item, order: places.get(item.order)! })) });
  }

  function move(index: number, to: number) {
    const queue = state.queue.slice();
    if (!queue[index] || !queue[to]) return;
    queue.splice(to, 0, ...queue.splice(index, 1));
    const active = queue.indexOf(current());
    update({ queue: state.shuffle ? queue : queue.map((entry, order) => ({ ...entry, order })), index: active });
  }

  function stopForSleep() {
    clearTimeout(sleepTimer);
    holding = undefined;
    if (state.playing) toggle();
    update({ sleepAt: null, slept: true });
    volume();
  }

  // Reports from the player end the timer too: Android holds timers back while the phone is locked.
  function sleepUntil(at: number | null) {
    clearTimeout(sleepTimer);
    if (at === END_OF_SONG) cancelStandby();
    update({ sleepAt: at, slept: undefined });
    volume();
    const left = sleepLeft(at);
    if (Number.isFinite(left)) sleepTimer = setTimeout(stopForSleep, left);
  }

  return {
    subscribe(fn: () => void) { subscribers.add(fn); return () => { subscribers.delete(fn); }; },
    snapshot: () => state,
    controls: { play, mix, goBack, transfer, replace, follow, bend, moveOutput, select, toggle, next: () => advance(false), previous, seek,
      configure, enqueue, restore, remove, move, clear, clearUpcoming, sleep: (choice: number) => sleepUntil(sleepTime(choice)), sleepUntil, announce, stopVoice, singAt, screenOn, lendLockScreen, holdAutoplay },
    persist, checkOutput,
    /** Stops and saves. The next play starts it again. */
    dispose() {
      clearTimeout(sleepTimer);
      release();
      update({ playing: false, loading: false, sleepAt: null });
      persist();
    },
  };
}
