import { libraryLinks } from "@mint/client/playback";
import React, { createContext, useContext, useEffect, useMemo, useRef, useState } from "react";
import { AppState } from "react-native";
import { useQuiet } from "../../hooks/useQuiet";
import type { Client, Player, Track } from "../../types";
import { phoneName } from "../devices/name";
import type { NativePlayer } from "../player/engine";
import { remote } from "../player/remote";
import { JAM_MAX_SONGS, canAdd, canControl, canEdit, expectedPositionMs, freshReactions, jamPick, seedJam, type JamReaction } from "../../../../web/src/browser/jam-state";
import { actionQueue, moveBy, removal, type Body } from "./actions";
import { idBatches } from "@mint/client/library";
import { jamFollower, songsAhead } from "./follow";

export type Member = {
  userId: string; name: string;
  /** The one device of theirs that plays the Jam; missing on an older server. */
  audioDevice?: { id: string; name: string } | null;
};

export type Song = {
  trackId: string; title: string; artist: string; album?: string | null;
  artworkUrl: string | null; durationSec: number | null; explicit?: boolean;
};

export const asTrack = (song: Song): Track => ({
  id: song.trackId, title: song.title, artist: song.artist, album: song.album ?? undefined,
  thumb: song.artworkUrl ?? undefined, duration: (song.durationSec ?? 0) * 1000, explicit: song.explicit,
  ...libraryLinks(song.artist, song.album),
});

export type Entry = Song & { entryId: number; addedBy: Member };

export type Jam = {
  id: string; code: string; name: string; isHost: boolean; hostId: string; nextHostId?: string | null;
  settings: { guestsCanAdd: boolean; guestsCanControl: boolean; /** Missing on an older server. */ visitorsCanAdd?: boolean };
  members: Member[]; queue: Entry[]; serverNowMs: number; revision: number;
  /** The emoji members can send; missing on an older server. */
  reactions?: string[];
  playback: { entryId: number | null; playing: boolean; positionMs: number; updatedAtMs: number };
};

export type ProviderProps = {
  client: Client; player: Player; offline: boolean; notify(message: string): void; children: React.ReactNode;
};

export type Session = {
  jam: Jam | null; busy: boolean; error?: string; retry(): void; user: string; notify(message: string): void;
  /** Waits its turn behind earlier taps. Null when it wasn't done; a refusal has then already been shown. */
  post(path: string, body?: Body): Promise<Jam | null>;
  /** Starts a Jam that goes on with what `from` is playing. Null when it didn't start; why has then already been shown. */
  start(from: Player): Promise<Jam | null>;
  /** Adds these songs, at the end or after the current one. `quiet` is for songs found later, which join without a message. */
  add(tracks: Track[], how?: { next?: boolean; quiet?: boolean }): Promise<void>;
  /** Paused on this phone only, from the lock screen or headphones; `rejoin` picks the Jam up where it is now. */
  held: boolean; rejoin(): void;
  /** This phone only adds songs to the Jam and plays nothing. Remembered for this Jam. `elsewhere` is what plays it instead. */
  silent: boolean; elsewhere?: string; listenHere(jamId: string, on: boolean): void;
  /** Sends an emoji to everyone's screen; `onReaction` hears all of them, this phone's own included. */
  react(emoji: string): void; onReaction(show: (emoji: string) => void): () => void;
  /** Where the Jam's song is now, in seconds. */
  position(): number;
  /** This phone's own player: a Jam plays here, whatever other devices are doing. */
  player: Player;
};

export const JamContext = createContext<Session | null>(null);

export const reason = (error: unknown) => error instanceof Error ? error.message : "Couldn’t reach the Jam.";

export const endpoint = (jam: Jam) => `/api/jams/${encodeURIComponent(jam.id)}`;

/** This phone, among everything that reacts. */
const self = Math.random().toString(36).slice(2);

export function SocialProvider({ player, client, offline, notify, children }: ProviderProps) {
  const [jam, setJam] = useState<Jam | null>(null);
  const [busy, setBusy] = useState(false);
  const [checking, setChecking] = useState(true);
  const [error, setError] = useState<string>();
  const [attempt, retry] = React.useReducer(n => n + 1, 0);
  const current = useRef<Jam | null>(null);
  const [silentJam, setSilentJam] = useState(() => client.read<string>("jamSilent"));
  const live = useRef({ player: player as NativePlayer, notify, silentJam });
  live.current = { player: player as NativePlayer, notify, silentJam };
  const follower = useRef(jamFollower());
  /** This phone, among the devices that could play a Jam. */
  const [here] = useState(() => {
    const id = client.read<string>("jamDevice") ?? Math.random().toString(36).slice(2) + Date.now().toString(36);
    client.write("jamDevice", id);
    return id;
  });
  /** A choice the server hasn't answered yet; until then what it says about this phone is old. */
  const choice = useRef<{ jamId: string } | undefined>(undefined);
  const deviceOf = (view: Jam) => view.members.find(member => member.userId === client.user.id)?.audioDevice;
  const [held, setHeld] = useState(false);
  const heard = useRef({ position: 0, at: 0 });
  const wake = useRef<(now?: boolean) => void>(undefined);
  const clockOffset = useRef(0);
  const generation = useRef(0);
  const owner = useRef(client);
  const [actions] = useState(() => actionQueue(setBusy));
  const [watchers] = useState(() => new Set<(emoji: string) => void>());
  const showReaction = (emoji: string) => watchers.forEach(show => show(emoji));

  function apply(view: Jam | null, sampledAt = Date.now()) {
    const old = current.current;
    if (view && old?.id === view.id && view.revision < old.revision) return;
    if (!view && old) {
      live.current.player.follow(null);
      if (live.current.player.playing) live.current.player.toggle();
      follower.current = jamFollower();
      setHeld(false);
    }
    if (view?.isHost && old?.id === view.id && !old.isHost) live.current.notify("You’re the host of this Jam now.");
    if (view) clockOffset.current = view.serverNowMs - sampledAt;
    const device = view && deviceOf(view);
    if (device && choice.current?.jamId !== view.id) place(view.id, device.id === here);
    current.current = view;
    setJam(view);
    setError(undefined);
  }

  /** The Jam's songs were everyone's, so they don't stay behind in this phone's own queue. */
  function finish() {
    const silent = current.current?.id === live.current.silentJam;
    apply(null);
    if (!silent) live.current.player.clear();
  }

  function listenHere(jamId: string, on: boolean) {
    place(jamId, on);
    const mine = choice.current = { jamId }, view = current.current;
    // Before joining it is only remembered; the same choice afterwards tells the server.
    if (view?.id !== jamId) return;
    const device = deviceOf(view);
    if (device === undefined || (device?.id === here) === on) return void (choice.current = undefined);
    const asked = Date.now();
    client.request<Jam>(`${endpoint(view)}/audio-device`, "POST", { deviceId: on ? here : "", name: on ? phoneName(client).slice(0, 60) : "" })
      .then(next => {
        if (choice.current === mine) choice.current = undefined;
        if (current.current?.id === jamId) apply(next, (asked + Date.now()) / 2);
      }, e => {
        if (choice.current === mine) choice.current = undefined;
        notify(reason(e));
      });
  }

  function place(jamId: string, on: boolean) {
    if (on === (live.current.silentJam !== jamId)) return;
    live.current.silentJam = on ? undefined : jamId;
    client.write("jamSilent", live.current.silentJam);
    setSilentJam(live.current.silentJam);
    if (current.current?.id !== jamId) return;
    follower.current = jamFollower();
    setHeld(false);
    if (!on) {
      live.current.player.follow(null);
      live.current.player.clear();
    }
  }

  function ended() {
    finish();
    live.current.notify("This Jam ended or you’re no longer a member.");
  }

  useEffect(() => {
    const epoch = ++generation.current;
    actions.clear();
    setChecking(!offline);
    if (owner.current !== client) {
      apply(null);
      live.current.silentJam = client.read<string>("jamSilent");
      setSilentJam(live.current.silentJam);
    }
    owner.current = client;
    if (offline) {
      // A locked phone plays on through a short gap, such as Wi-Fi to mobile data. In hand, it is free for downloads.
      const drop = () => { if (AppState.currentState === "active") apply(null); };
      drop();
      const opened = AppState.addEventListener("change", drop);
      return () => { generation.current++; opened.remove(); };
    }
    const start = Date.now();
    client.request<{ jam: Jam | null }>("/api/jams/current").then(result => {
      if (generation.current !== epoch) return;
      follower.current.retry();
      if (!result.jam && current.current) ended();
      else apply(result.jam, (start + Date.now()) / 2);
    }).catch(e => {
      if (generation.current === epoch) setError(reason(e));
    }).finally(() => {
      if (generation.current === epoch) setChecking(false);
    });
    return () => { generation.current++; };
  }, [client, offline, attempt]);

  useEffect(() => {
    if (!jam || offline) return;
    const id = jam.id;
    let stopped = false, delay = 1000, round = 0, askedAt = 0, dueAt = 0, seen = jam.serverNowMs;
    let timer: ReturnType<typeof setTimeout>;
    function again(wait: number) {
      dueAt = Date.now() + wait;
      timer = setTimeout(poll, wait);
    }
    async function poll() {
      clearTimeout(timer);
      dueAt = 0;
      const view = current.current, turn = ++round;
      if (stopped || !view || view.id !== id) return;
      askedAt = Date.now();
      try {
        const result = await client.request<(Jam | { unchanged: true; serverNowMs: number }) & { reacted?: JamReaction[] }>(
          `${endpoint(view)}?since=${view.revision}&wait=1${view.reactions ? `&seen=${seen}` : ""}`);
        if (stopped || turn !== round || current.current?.id !== id) return;
        const fresh = freshReactions(result.reacted, seen, self);
        seen = fresh.seen;
        if (AppState.currentState === "active") fresh.emoji.forEach(showReaction);
        // A long poll includes server wait time, so use arrival rather than the midpoint.
        if ("unchanged" in result) clockOffset.current = result.serverNowMs - Date.now();
        else apply(result);
        setError(undefined);
        delay = 1000;
        const { playing, updatedAtMs } = current.current.playback;
        // Locked and silent there is neither a timer nor a player report, so ask on at once: the Jam may be about to resume.
        if (AppState.currentState !== "active" && !live.current.player.playing && !follower.current.held && live.current.silentJam !== id &&
            (playing || Date.now() + clockOffset.current - updatedAtMs < 600000)) void Promise.resolve().then(poll);
        else again(250);
      } catch (e) {
        if (stopped || turn !== round || current.current?.id !== id) return;
        const status = (e as { status?: number })?.status;
        if (status === 404 || status === 410) return ended();
        setError(`Reconnecting… ${reason(e)}`);
        again(delay);
        delay = Math.min(10000, delay * 2);
      }
    }
    // Android pauses timers behind the lock screen, request timeouts included, but the player keeps reporting.
    wake.current = now => {
      if (dueAt ? now || Date.now() >= dueAt : Date.now() - askedAt > 30000) void poll();
    };
    void poll();
    return () => { stopped = true; wake.current = undefined; clearTimeout(timer); };
  }, [jam?.id, client, offline]);

  function post(path: string, body: Body = {}): Promise<Jam | null> {
    if (offline || checking || current.current?.id !== jam?.id) return Promise.resolve(null);
    if (path === "playback" && (body as { action?: string }).action !== "pause") follower.current.rejoin();
    return actions.run(async () => {
      const view = current.current;
      // The Jam it was meant for may have ended while it waited.
      if (view?.id !== jam?.id) return null;
      const data = typeof body === "function" ? view && body(view) : body;
      if (!data) return null;
      const epoch = generation.current;
      const start = Date.now();
      try {
        const result = await client.request<Jam | { ok: true }>(
          view ? `${endpoint(view)}/${path}` : `/api/jams/${path}`, "POST", data);
        if (epoch !== generation.current || current.current?.id !== view?.id) return null;
        const next = "ok" in result ? null : result;
        if (next) apply(next, (start + Date.now()) / 2);
        else finish();
        return next;
      } catch (e) {
        if (epoch !== generation.current || current.current?.id !== view?.id) return null;
        const status = (e as { status?: number })?.status;
        if (view && status === 410) ended();
        else {
          // The taps behind it would fail too, and shouldn't arrive long after they were made.
          const dropped = !status || status === 429 || status >= 500 ? actions.clear() : 0;
          notify(dropped > 1 ? "Couldn’t reach the Jam. Your last changes weren’t made." : reason(e));
        }
        return null;
      }
    });
  }

  function react(emoji: string) {
    const view = current.current;
    if (!view || offline) return;
    showReaction(emoji);
    client.request(`${endpoint(view)}/react`, "POST", { emoji, from: self }).catch(e => notify(reason(e)));
  }

  function onReaction(show: (emoji: string) => void) {
    watchers.add(show);
    return () => { watchers.delete(show); };
  }

  function start(from: Player): Promise<Jam | null> {
    if (offline || checking || current.current) return Promise.resolve(null);
    const asked = Date.now();
    return actions.run(async () => {
      if (current.current) return null;
      const epoch = generation.current;
      let view = null as Jam | null, sampledAt = 0;
      const send = async (path: string, body: object): Promise<Jam> => {
        const sent = Date.now();
        const next = view = await client.request<Jam>(path, "POST", body);
        sampledAt = (sent + Date.now()) / 2;
        return next;
      };
      try {
        const { id } = await send("/api/jams", {});
        // Shown once its songs are in: an empty Jam would stop the music first.
        const positionMs = from.position * 1000 + (from.playing ? Date.now() - asked : 0);
        await seedJam(from.queue.slice(from.index).map(track => track.id), from.current ? { positionMs, playing: from.playing } : null,
          step => send(`/api/jams/${encodeURIComponent(id)}/${step.path}`, step.body));
      } catch (e) {
        if (epoch === generation.current) notify(view && (e as { status?: number })?.status !== 422 ? "Your songs couldn’t be carried into the Jam." : reason(e));
      }
      if (!view || epoch !== generation.current) return null;
      // The Jam plays on this phone, so another device that was playing makes way.
      if ((from as NativePlayer).device && from.playing) from.toggle();
      apply(view, sampledAt);
      listenHere(view.id, true);
      return view;
    });
  }

  async function add(tracks: Track[], { next = false, quiet = false } = {}) {
    const view = current.current;
    if (!view || !tracks.length) return;
    if (!canAdd(view)) return quiet ? undefined : notify("Only the host can add songs.");
    if (await post("queue", { op: "add", trackIds: tracks.slice(0, JAM_MAX_SONGS).map(track => track.id), playNext: next }) && !quiet) notify("Added to the Jam.");
  }

  /** Any member may report a finished song. It doesn't wait behind taps: a stuck one must not stop the music. */
  function report(view: Jam, entryId: number) {
    const start = Date.now(), epoch = generation.current;
    void client.request<Jam>(`${endpoint(view)}/playback`, "POST", { action: "ended", entryId }).then(next => {
      if (epoch === generation.current && current.current?.id === view.id) apply(next, (start + Date.now()) / 2);
    }, () => { /* The follower asks again while the Jam is behind. */ });
  }

  const tick = useRef(() => {});
  tick.current = () => {
    const view = current.current, p = live.current.player, now = Date.now();
    if (!view || offline) return;
    wake.current?.();
    if (live.current.silentJam === view.id) {
      if (p.playing) p.toggle();
      const { ended } = follower.current.watch(view, now, now + clockOffset.current);
      if (ended !== undefined) report(view, ended);
      return;
    }
    // The player reports twice a second; in between, the song moves on.
    if (p.position !== heard.current.position || !p.playing || p.loading) heard.current = { position: p.position, at: now };
    const position = p.position + (p.playing ? (now - heard.current.at) / 1000 : 0);
    const queued = (p.queue as (Track & { entryId?: number })[]).slice(p.index).map(track => track.entryId);
    const step = follower.current.step(view, {
      entryId: queued[0], queued, position, duration: p.duration, playing: p.playing, loading: p.loading, failed: !!p.failed, slept: p.slept,
    }, now, now + clockOffset.current);
    const songs = () => songsAhead(view).map(song => ({ ...asTrack(song), entryId: song.entryId }));
    if (step.load) p.follow(songs(), step.load);
    else if (step.tail) p.follow(songs());
    if (step.seek !== undefined) p.seek(step.seek);
    if (step.toggle) p.toggle();
    if (step.ended !== undefined) report(view, step.ended);
    // A song that broke off offers Play again, like a pause on this phone.
    setHeld(follower.current.held || !!p.failed);
  };
  // The car may keep this player after the app is gone.
  useEffect(() => () => { if (current.current) live.current.player.follow(null); }, []);
  // Every report from the player renders this, also behind the lock screen; the timer covers a silent player.
  useEffect(() => { tick.current(); });
  useEffect(() => {
    if (!jam || offline) return;
    const timer = setInterval(() => tick.current(), 500);
    const resume = AppState.addEventListener("change", state => {
      if (state === "active") { wake.current?.(true); tick.current(); }
    });
    return () => { clearInterval(timer); resume.remove(); };
  }, [jam?.id, offline]);
  // Coming back to the phone after a lost connection looks for the Jam again.
  useEffect(() => {
    if (jam || !error || offline) return;
    const resume = AppState.addEventListener("change", state => { if (state === "active") retry(); });
    return () => resume.remove();
  }, [!jam, error, offline]);

  const skip = useRef<(command: "next" | "previous") => void>(() => {});
  skip.current = command => jam && canControl(jam) ? void post("playback", { action: command }) : notify("The host controls playback.");
  useEffect(() => jam ? remote.onSkip(command => skip.current(command)) : undefined, [jam?.id]);

  function rejoin() {
    follower.current.rejoin();
    tick.current();
  }

  const other = jam && deviceOf(jam);
  const session = useQuiet<Session>({ jam, post, start, add, notify, retry, error, busy: busy || checking, user: client.user.id, player, held, rejoin, react, onReaction,
    silent: !!jam && silentJam === jam.id, elsewhere: other && other.id !== here ? other.name || "another device" : undefined, listenHere,
    position: () => jam ? expectedPositionMs(jam.playback, Date.now() + clockOffset.current) / 1000 : 0 },
    ["jam", "error", "busy", "user", "held", "silent", "elsewhere"]);
  return <JamContext.Provider value={session}>
    {children}
  </JamContext.Provider>;
}

/** Presents the shared queue to the rest of the app without mutating the native transport. `chose` hears what this listener plays. */
export function useSocialPlayer<T extends Player>(player: T, chose?: (track: Track) => void): T {
  const session = useContext(JamContext);
  const jam = session?.jam;
  const queue = useMemo(() => jam?.queue.map((song, order) => ({ ...asTrack(song), order })) ?? [], [jam]);
  // Without a player reporting here, the song's progress comes from the clock.
  const [, redraw] = React.useReducer(n => n + 1, 0);
  const timed = !!session?.silent && !!jam?.playback.playing;
  useEffect(() => {
    if (!timed) return;
    const timer = setInterval(redraw, 500);
    return () => clearInterval(timer);
  }, [timed]);
  if (!session || !jam) return player;
  const { post, add, notify, user, silent } = session;
  player = session.player as T;
  const index = jam.queue.findIndex(e => e.entryId === jam.playback.entryId);
  const deny = () => notify("Leave the Jam to do that on your own.");
  const listening = jam.playback.playing && !session.held;
  const control = (action: string, fields?: object) => canControl(jam)
    ? void post("playback", { action, ...fields }) : notify("The host controls playback.");
  const edit = (i: number, toIndex?: number) => {
    const e = jam.queue[i];
    if (!e || !canEdit(jam, e, user)) return deny();
    void post("queue", toIndex == null ? removal(e.entryId) : moveBy(e.entryId, toIndex - i));
  };
  // As in the browser: playing replaces the Jam's queue for everyone, and a guest who can't do that adds to it.
  const play = async (tracks: Track[], tapped?: number) => {
    const picked = jamPick(tracks, tapped, canControl(jam));
    if (!picked.length) return;
    if (!canControl(jam)) return add(picked);
    chose?.(picked[0]);
    if (await post("queue", { op: "replace", trackIds: picked.map(track => track.id), startIndex: 0 })) {
      // Also where this phone was paused, or its sleep timer ended.
      session.rejoin();
      notify("Playing in the Jam.");
    }
  };
  const duration = jam.queue[index]?.durationSec ?? 0, position = session.position();
  return {
    ...player, ...silent && { loading: false, failed: false, duration, position: duration ? Math.min(position, duration) : position },
    queue, index, current: queue[index], playing: listening,
    toggle: () => session.held && jam.playback.playing ? session.rejoin() : control(listening ? "pause" : "play"),
    previous: () => control("previous"), next: () => control("next"),
    seek: (seconds: number) => control("seek", { positionMs: Math.round(seconds * 1000) }),
    select: (i: number) => control("jump", { entryId: jam.queue[i]?.entryId }),
    remove: (i: number) => edit(i), move: edit, clear: deny, enqueue: (track: Track, next = false) => void add([track], { next }),
    clearUpcoming: canControl(jam) ? () => void post("queue", { op: "clear" }) : null,
    restore: canAdd(jam) ? (tracks: Track[]) => {
      for (const trackIds of idBatches(tracks.map(track => track.id), JAM_MAX_SONGS)) void post("queue", { op: "add", trackIds });
    } : undefined,
    mayEdit: (i: number) => !!jam.queue[i] && canEdit(jam, jam.queue[i], user),
    play: (tracks: Track[], tapped?: number) => void play(tracks, tapped), mix: undefined,
  };
}
