import { idBatches } from "@mint/client/library";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useLivePlayer, type SteadyState } from "@/components/app/player";
import { useToast } from "@/components/ui/toast";
import { createServerClock } from "@/lib/playback-sync";
import { randomId } from "@/lib/id";
import { deviceName } from "@/lib/device-name";
import { jamBridge } from "@/lib/jam-bridge";
import { itemCollection, loadCollection, shuffled } from "@/lib/browser-catalog";
import type { PlayerCommand, PlayerItem } from "@/lib/player-protocol";
import {
  JamError, claimJamAudio, createJam, currentJam, endJam, jamPlayback, jamQueue, jamSettings, joinJam, leaveJam, pollJam, reactInJam, removeJamMember, rotateJamCode,
  type PlaybackAction, type QueueOp,
} from "./jam-api";
import { JamContext, type JamApi } from "./jam-context";
import { useImportStore } from "./imports";
import { JamPanel } from "./jam-panel";
import {
  ABANDONED_MS, ENDED_GRACE_MS, canAdd, canControl, canEdit, diffMembers, driftDecision, entryDurationMs, expectedPositionMs, finishedNaturally, freshReactions,
  isStale, JAM_MAX_SONGS, jamMove, jamPick, localQueueIndex, planQueueSync, playingIndex, seedJam, seekLock, type JamEntry, type JamView, type SeekLock,
} from "./jam-state";

type PlayCommand = { action: "play"; item: PlayerItem; shuffle?: boolean } | Extract<PlayerCommand, { action: "collection" | "items" }>;

const toItem = (entry: JamEntry): PlayerItem => ({
  id: entry.trackId, type: "track", title: entry.title, artist: entry.artist, ...(entry.artworkUrl ? { thumb: entry.artworkUrl } : {}), ...(entry.explicit ? { explicit: true } : {}),
});

type Timing = { sentAt: number; receivedAt: number; waited?: boolean };

/**
 * Owns the listener's Jam: long-polls it, keeps the local player following it, and routes local transport to it.
 * Mounted once inside the player provider.
 */
export function JamProvider({ userId, children }: { userId: string; children: React.ReactNode }) {
  const player = useLivePlayer();
  const { showToast } = useToast();
  const imports = useImportStore();
  const [jam, setJam] = useState<JamView | null>(null);
  const [checking, setChecking] = useState(true);
  const [busy, setBusy] = useState(false);
  const [panelOpen, setPanelOpen] = useState(false);
  // One device per listener plays the audio; the others stay silent remote controls. This tab's id identifies it.
  const deviceId = useRef("");
  if (!deviceId.current) {
    try { deviceId.current = sessionStorage.getItem("mint:jam-device") ?? ""; } catch { /* Private mode: fall back to a per-load id. */ }
    if (!deviceId.current) { deviceId.current = randomId(); try { sessionStorage.setItem("mint:jam-device", deviceId.current); } catch { /* Not persisted. */ } }
  }
  const jamRef = useRef<JamView | null>(null);
  const clock = useRef(createServerClock(30_000));
  const playerRef = useRef(player);
  useEffect(() => { playerRef.current = player; });
  const toast = useRef(showToast);
  useEffect(() => { toast.current = showToast; });

  const loaded = useRef<string[]>([]);
  const lock = useRef<SeekLock>(null);
  const running = useRef(false), again = useRef(false);
  const failUntil = useRef(0), commandLock = useRef(0), ownChangeUntil = useRef(0);
  /** The song and start this device last tried to play, so one it can't play isn't tried over and over. */
  const tried = useRef("");
  const endedPending = useRef(new Map<string, number>());
  const last = useRef<{ entryId: string | undefined; time: number; duration: number; playing: boolean } | null>(null);
  const autoplayWarned = useRef(false);
  const reconcileRef = useRef<() => void>(() => {});

  const local = useCallback((command: PlayerCommand) => {
    const current = playerRef.current;
    return current ? jamBridge.bypass(() => current.command(command)) : Promise.resolve(false);
  }, []);

  const teardown = useCallback((message?: string) => {
    const had = jamRef.current;
    if (had) imports?.stop();
    jamRef.current = null; loaded.current = []; lock.current = null; last.current = null;
    endedPending.current.clear();
    setJam(null); setPanelOpen(false);
    for (const audio of document.querySelectorAll<HTMLAudioElement>("#mint-browser-audio, #mint-browser-standby")) audio.muted = false;
    // The Jam queue was collaborative, so it doesn't carry back into the listener's own queue.
    if (had) void local({ action: "items", items: [] });
    // A poll or request already in flight can report the same ending again; only the first one speaks.
    if (had && message) toast.current(message, "neutral");
  }, [local, imports]);

  const applyView = useCallback((view: JamView, timing: Timing) => {
    const previous = jamRef.current;
    if (isStale(previous, view)) return false;
    clock.current.observe(view.serverNowMs, timing.waited ? timing.receivedAt : (timing.sentAt + timing.receivedAt) / 2);
    if (view.members.length && !view.members.some((member) => member.userId === userId)) {
      teardown("You’re no longer in this Jam.");
      return false;
    }
    if (previous?.id === view.id) {
      for (const event of diffMembers(previous.members, view.members, userId)) {
        toast.current(`${event.member.name} ${event.kind === "joined" ? "joined" : "left"} the Jam`, "neutral");
      }
      if (view.isHost && !previous.isHost) toast.current("You’re the host of this Jam now.", "neutral");
    } else {
      // What a guest was still waiting for was meant for their own queue, not for everyone.
      if (!view.isHost) imports?.stop();
      loaded.current = []; lock.current = null; endedPending.current.clear();
    }
    // Once the Jam moved on, going back to that song is a new listen.
    if (previous?.playback.entryId !== view.playback.entryId) endedPending.current.clear();
    jamRef.current = view;
    setJam(view);
    reconcileRef.current();
    return true;
  }, [teardown, userId, imports]);

  const fail = useCallback((error: unknown, fallback: string) => {
    if (error instanceof JamError && (error.status === 404 || error.ended)) {
      teardown(error.ended ? "The Jam ended." : "This Jam isn’t available any more.");
      return;
    }
    toast.current(error instanceof Error && error.message ? error.message : fallback, "error");
  }, [teardown]);

  // The listener may already be in a Jam (another tab, an earlier visit).
  useEffect(() => {
    let active = true;
    void currentJam().then((result) => { if (active && result.view) applyView(result.view, result); })
      .catch(() => { /* No Jam is the common case; a failed check just shows no Jam. */ })
      .finally(() => { if (active) setChecking(false); });
    return () => { active = false; };
  }, [applyView]);

  const jamId = jam?.id ?? null;
  useEffect(() => {
    if (!jamId) return;
    const controller = new AbortController();
    const sleep = (ms: number) => new Promise<void>((resolve) => { const timer = setTimeout(resolve, ms); controller.signal.addEventListener("abort", () => { clearTimeout(timer); resolve(); }, { once: true }); });
    void (async () => {
      let delay = 1000, seen = jamRef.current?.serverNowMs ?? 0;
      while (!controller.signal.aborted) {
        const started = Date.now();
        try {
          const result = await pollJam(jamId, jamRef.current?.revision ?? 0, controller.signal, jamRef.current?.reactions ? seen : undefined);
          if (controller.signal.aborted) return;
          delay = 1000;
          const fresh = freshReactions(result.reacted, seen, deviceId.current);
          seen = fresh.seen;
          fresh.emoji.forEach((emoji) => jamBridge.showReaction(emoji));
          if (result.kind === "view") applyView(result.view, { ...result, waited: true });
          else clock.current.observe(result.serverNowMs, result.receivedAt);
          if (Date.now() - started < 250) await sleep(250);
        } catch (error) {
          if (controller.signal.aborted) return;
          if (error instanceof JamError && (error.status === 404 || error.ended || error.status === 401)) {
            if (error.status === 401) window.dispatchEvent(new Event("mint:session-expired"));
            else teardown(error.ended ? "The Jam ended." : "This Jam isn’t available any more.");
            return;
          }
          await sleep(delay);
          delay = Math.min(delay * 2, 8000);
        }
      }
    })();
    return () => controller.abort();
  }, [jamId, applyView, teardown]);

  /** Choosing a song starts the music again after a sleep timer stopped it. */
  const wake = useCallback(() => { if (playerRef.current?.state.slept) void local({ action: "sleep", value: 0 }); }, [local]);

  const post = useCallback(async (action: PlaybackAction) => {
    const current = jamRef.current;
    if (!current) return null;
    try {
      const result = await jamPlayback(current.id, action);
      applyView(result.view, result);
      if (["next", "previous", "jump"].includes(action.action)) wake();
      return result.view;
    } catch (error) { fail(error, "The Jam couldn’t apply that."); return null; }
  }, [applyView, fail, wake]);

  const sendEnded = useCallback((entryId: string) => {
    const current = jamRef.current;
    if (!current || (endedPending.current.get(entryId) ?? 0) > Date.now()) return;
    endedPending.current.set(entryId, Date.now() + ENDED_GRACE_MS);
    void jamPlayback(current.id, { action: "ended", entryId }).then((result) => { if (jamRef.current?.id === current.id) applyView(result.view, result); })
      .catch(() => { /* It is reported again while the Jam is behind. */ });
  }, [applyView]);

  const step = useCallback(async () => {
    const current = jamRef.current, p = playerRef.current;
    if (!current || !p) return;
    const now = Date.now();
    if (now < failUntil.current) return;
    const silent = current.members.find((member) => member.userId === userId)?.audioDevice?.id !== deviceId.current;
    // Muting (not lowering volume) keeps playback running and autoplay-eligible while staying silent.
    for (const audio of document.querySelectorAll<HTMLAudioElement>("#mint-browser-audio, #mint-browser-standby")) audio.muted = silent;
    // After a reload the browser blocks audible autoplay until the page gets a click or key press, so wait instead of erroring.
    // After a sleep timer only the listener starts the music again.
    const slept = !!p.state.slept, mayPlay = !slept && (silent || (navigator.userActivation?.hasBeenActive ?? true));
    const entry = current.queue[playingIndex(current)];
    if (!current.queue.length) {
      if (loaded.current.length) { loaded.current = []; ownChangeUntil.current = now + 1500; await local({ action: "items", items: [] }); }
      return;
    }
    const length = entry && loaded.current[localQueueIndex(p.state)] === entry.entryId && p.state.duration || entryDurationMs(entry);
    if (entry && length && expectedPositionMs(current.playback, clock.current.now(now)) > length + ABANDONED_MS) return sendEnded(entry.entryId);
    const attempt = entry ? `${entry.entryId}:${current.playback.updatedAtMs}` : "";
    const plan = planQueueSync(loaded.current, current.queue);
    if (plan.kind === "append" && entry && loaded.current.includes(entry.entryId)) {
      for (const added of plan.entries) {
        if (!(await local({ action: "add-to-queue", item: toItem(added) }))) { failUntil.current = Date.now() + 5000; loaded.current = []; return; }
        loaded.current.push(added.entryId);
      }
    }
    const localEntry = loaded.current[localQueueIndex(p.state)];
    if (!entry) {
      if (plan.kind !== "same" && p.state.track === null) {
        loaded.current = current.queue.map((item) => item.entryId);
        ownChangeUntil.current = now + 1500;
        await local({ action: "items", items: current.queue.map(toItem), index: 0, paused: true, shared: true });
      } else if (p.state.playing) await local({ action: "pause" });
      return;
    }
    if (localEntry !== entry.entryId || planQueueSync(loaded.current, current.queue).kind !== "same") {
      // The local player already moved on after finishing the entry; the Jam hasn't caught up with our "ended" report yet.
      if ((endedPending.current.get(entry.entryId) ?? 0) > now && localEntry !== undefined) return;
      const expected = expectedPositionMs(current.playback, clock.current.now(now), entryDurationMs(entry));
      loaded.current = current.queue.map((item) => item.entryId);
      ownChangeUntil.current = now + 2000;
      lock.current = seekLock(now, expected);
      tried.current = attempt;
      const ok = await local({ action: "items", items: current.queue.map(toItem), index: current.queue.indexOf(entry),
        position: expected, paused: !(current.playback.playing && mayPlay), shared: true });
      if (!ok) { failUntil.current = Date.now() + 5000; loaded.current = []; }
      else if (current.playback.playing && !slept && !playerRef.current?.state.playing && !playerRef.current?.state.failed && !autoplayWarned.current) {
        autoplayWarned.current = true;
        toast.current("Press play to join the music — your browser blocked autoplay.", "neutral");
      }
      return;
    }
    const state = p.state;
    const expected = expectedPositionMs(current.playback, clock.current.now(now), state.duration || entryDurationMs(entry));
    const finished = state.duration > 0 && state.time >= state.duration - 1500;
    const action = driftDecision({ expectedMs: expected, localMs: state.time, jamPlaying: current.playback.playing && !finished,
      localPlaying: state.playing, lock: lock.current, now, transitioning: state.transitioning });
    if (action === "play" && state.failed && tried.current === attempt) return;
    if (action === "seek") { lock.current = seekLock(now, expected); await local({ action: "seek", value: expected }); }
    else if (action === "play" && !mayPlay) {
      if (!slept && !autoplayWarned.current) { autoplayWarned.current = true; toast.current("Press play to join the music — your browser blocked autoplay.", "neutral"); }
    } else if ((action === "play" || action === "pause") && now >= commandLock.current) {
      commandLock.current = now + 1500;
      tried.current = attempt;
      const ok = await local({ action: action === "play" ? "resume" : "pause" });
      if (action === "play" && ok && !playerRef.current?.state.playing && !playerRef.current?.state.failed && !autoplayWarned.current) {
        autoplayWarned.current = true;
        toast.current("Press play to join the music — your browser blocked autoplay.", "neutral");
      }
    }
  }, [local, sendEnded, userId]);

  const reconcile = useCallback(() => {
    if (running.current) { again.current = true; return; }
    running.current = true;
    void (async () => {
      try { do { again.current = false; await step(); } while (again.current); }
      catch { failUntil.current = Date.now() + 5000; }
      finally { running.current = false; }
    })();
  }, [step]);
  useEffect(() => { reconcileRef.current = reconcile; });

  useEffect(() => {
    if (!jamId) return;
    const timer = window.setInterval(reconcile, 1000);
    const visible = () => { if (document.visibilityState === "visible") reconcile(); };
    document.addEventListener("visibilitychange", visible);
    return () => { window.clearInterval(timer); document.removeEventListener("visibilitychange", visible); };
  }, [jamId, reconcile]);

  // Report the local track finishing, so the Jam advances even when the host's player is closed.
  const state = player?.state;
  useEffect(() => {
    const current = jamRef.current;
    if (!current || !state) { last.current = null; return; }
    const entryId = loaded.current[localQueueIndex(state)];
    const previous = last.current;
    if (previous?.entryId && Date.now() > ownChangeUntil.current) {
      if (entryId !== previous.entryId && finishedNaturally(previous)) sendEnded(previous.entryId);
      else if (entryId === previous.entryId && previous.playing && !state.playing && state.duration > 0 && state.time >= state.duration - 1500) sendEnded(entryId);
    }
    last.current = { entryId, time: state.time, duration: state.duration, playing: state.playing };
    if (current.playback.playing !== state.playing) reconcile();
  }, [state, reconcile, sendEnded]);

  const run = useCallback(async (work: () => Promise<{ view: JamView } & Timing>, fallback: string) => {
    setBusy(true);
    try {
      const result = await work();
      applyView(result.view, result);
      return result.view;
    } catch (error) { fail(error, fallback); return null; }
    finally { setBusy(false); }
  }, [applyView, fail]);

  const selfAudio = jam?.members.find((member) => member.userId === userId)?.audioDevice;

  const listen = useCallback((jamId: string, on: boolean) =>
    run(() => claimJamAudio(jamId, on ? deviceId.current : "", on ? deviceName().slice(0, 60) : ""), on ? "This device couldn’t take over the audio." : "This device couldn’t be turned off."), [run]);

  const api = useMemo<JamApi>(() => {
    const id = () => jamRef.current?.id ?? "";
    return {
      jam, selfId: userId, checking, busy, panelOpen, listening: selfAudio?.id === deviceId.current, audioDevice: selfAudio ?? null,
      setListening: (value) => {
        if (jamRef.current) void listen(jamRef.current.id, value);
      },
      controls: !!jam && canControl(jam), canAddSongs: !!jam && canAdd(jam),
      openPanel: () => setPanelOpen(true), closePanel: () => setPanelOpen(false),
      create: async (name) => {
        // The host's own queue becomes the Jam's queue, from the song that's playing onward.
        const p = playerRef.current?.state;
        const at = p ? localQueueIndex(p) - p.queueOffset : -1;
        const carried = p ? p.queue.slice(Math.max(at, 0)).filter((item) => item.type === "track").map((item) => item.id) : [];
        const resume = p && at >= 0 && p.queue[at]?.type === "track" ? { positionMs: p.time, playing: p.playing } : null;
        const view = await run(() => createJam(name?.trim() || undefined), "The Jam could not start.");
        if (view) await listen(view.id, true);
        if (view) {
          try {
            await seedJam(carried, resume, async (next) => {
              const seeded = next.path === "queue" ? await jamQueue(view.id, next.body) : await jamPlayback(view.id, next.body);
              applyView(seeded.view, seeded);
              return seeded.view;
            });
          } catch (error) {
            toast.current(error instanceof JamError && error.status === 422 ? error.message : "Your queue couldn’t be carried into the Jam.", "neutral");
          }
        }
        if (view) toast.current("Jam started — invite people with the code or link.", "success");
        return !!view;
      },
      join: async (code, here) => {
        const view = await run(() => joinJam(code), "That code didn’t work.");
        // Joining again keeps the last choice on the server.
        const on = view?.members.find((member) => member.userId === userId)?.audioDevice?.id === deviceId.current;
        if (view && here !== on) await listen(view.id, here);
        if (view) toast.current(`Joined ${view.name || "the Jam"}`, "success");
        return !!view;
      },
      leave: async () => {
        setBusy(true);
        try { await leaveJam(id()); teardown("You left the Jam."); } catch (error) { fail(error, "You couldn’t leave the Jam."); } finally { setBusy(false); }
      },
      end: async () => {
        setBusy(true);
        try { await endJam(id()); teardown("Jam ended."); } catch (error) { fail(error, "The Jam couldn’t be ended."); } finally { setBusy(false); }
      },
      add: async (trackIds, playNext) => !!(await run(() => jamQueue(id(), { op: "add", trackIds, playNext }), "Songs couldn’t be added to the Jam.")),
      remove: async (entryId) => { await run(() => jamQueue(id(), { op: "remove", entryId }), "That song couldn’t be removed."); },
      move: async (entryId, toIndex) => { await run(() => jamQueue(id(), { op: "move", entryId, toIndex }), "That song couldn’t be moved."); },
      jump: async (entryId) => { await post({ action: "jump", entryId }); },
      settings: async (patch) => { await run(() => jamSettings(id(), patch), "Jam settings couldn’t be saved."); },
      rotateCode: async () => {
        if (await run(() => rotateJamCode(id()), "A new code couldn’t be made.")) toast.current("New code ready. The old code no longer works.", "success");
      },
      removeMember: async (memberId) => {
        if (await run(() => removeJamMember(id(), memberId), "That person couldn’t be removed.")) toast.current("Removed. The invite code changed too, so they can’t rejoin with the old one.", "success");
      },
    };
  }, [jam, userId, checking, busy, panelOpen, selfAudio, run, listen, post, teardown, fail, applyView]);

  const apiRef = useRef(api);
  /** What the last clear took out, for Undo. */
  const cleared = useRef<{ id: string; trackIds: string[] } | null>(null);
  useEffect(() => { apiRef.current = api; });

  const addSongs = useCallback((jamId: string, trackIds: string[], playNext = false, quiet = false) =>
    jamQueue(jamId, { op: "add", trackIds: [...new Set(trackIds)].slice(0, JAM_MAX_SONGS), playNext }).then((result) => {
      applyView(result.view, result);
      if (!quiet) toast.current("Added to the Jam", "success");
    }).catch((error: unknown) => fail(error, "That couldn’t be added to the Jam.")), [applyView, fail]);

  // Menus queue an album one song after another (last first for "Play next"); sent together they keep their order.
  const batch = useRef<{ jamId: string; playNext: boolean; trackIds: string[] } | null>(null);
  const queueTrack = useCallback((jamId: string, trackId: string, playNext: boolean) => {
    const open = batch.current;
    if (open && open.jamId === jamId && open.playNext === playNext) {
      if (playNext) open.trackIds.unshift(trackId); else open.trackIds.push(trackId);
      return;
    }
    const started = batch.current = { jamId, playNext, trackIds: [trackId] };
    setTimeout(() => {
      if (batch.current === started) batch.current = null;
      void addSongs(jamId, started.trackIds, playNext);
    }, 50);
  }, [addSongs]);

  // What the listener plays while in a Jam replaces the Jam's queue and plays for everyone; a guest who can't do that adds it.
  const playIntoJam = useCallback(async (jamId: string, command: PlayCommand, control: boolean) => {
    try {
      let tracks: PlayerItem[], tapped: number | undefined;
      if (command.action === "items") {
        tracks = command.items.filter((item) => item.type === "track"); tapped = command.index;
      } else {
        const item = command.action === "play" ? command.item : null;
        const collection = command.action === "collection" ? command.collection : item && (item.type !== "track" || item.albumId) ? itemCollection(item) : null;
        if (collection) {
          tracks = await loadCollection(collection, new AbortController().signal);
          const wanted = command.action === "collection" ? command.id : item?.type === "track" ? item.id : undefined;
          tapped = wanted ? Math.max(0, tracks.findIndex((track) => track.id === wanted)) : undefined;
        } else tracks = item ? [item] : [];
      }
      if (!tracks.length) { toast.current("There’s nothing to play there.", "neutral"); return; }
      if (command.shuffle) {
        const first = tapped === undefined ? undefined : tracks[tapped];
        tracks = shuffled(tracks);
        const at = first ? tracks.indexOf(first) : -1;
        if (at > 0) [tracks[0], tracks[at]] = [tracks[at]!, tracks[0]!];
        if (first) tapped = 0;
      }
      const trackIds = jamPick(tracks, tapped, control).map((track) => track.id);
      if (!control) return await addSongs(jamId, trackIds);
      imports?.playerTrackChanged(trackIds[0] ?? null);
      const result = await jamQueue(jamId, { op: "replace", trackIds, startIndex: 0 });
      applyView(result.view, result);
      wake();
      toast.current("Playing in the Jam", "success");
    } catch (error) { fail(error, "That couldn’t be played in the Jam."); }
  }, [applyView, fail, addSongs, imports, wake]);

  useEffect(() => {
    const deny = (message: string) => { toast.current(message, "neutral"); return true; };
    const blocked = "Leave the Jam to play on your own.";
    const entryAt = (queueId: string, state: SteadyState | undefined = playerRef.current?.state) => {
      const index = state ? state.queue.findIndex((item) => item.queueId === queueId) : -1;
      const entryId = index < 0 ? undefined : loaded.current[state!.queueOffset + index];
      return jamRef.current?.queue.find((entry) => entry.entryId === entryId);
    };
    jamBridge.register({
      open: () => setPanelOpen(true),
      start: () => setPanelOpen(true),
      react: (emoji) => {
        const current = jamRef.current;
        if (!current) return;
        jamBridge.showReaction(emoji);
        // A lost emoji never ends the Jam here; the poll finds out if it is over.
        void reactInJam(current.id, emoji, deviceId.current)
          .catch((error: unknown) => toast.current(error instanceof JamError ? error.message : "Your reaction didn’t get through.", "error"));
      },
      addFound: (trackIds) => {
        const current = jamRef.current;
        if (current && canAdd(current)) void addSongs(current.id, trackIds, false, true);
      },
      mayEdit: (queueId, state) => {
        const current = jamRef.current, entry = entryAt(queueId, state);
        return !!current && !!entry && canEdit(current, entry, userId);
      },
      intercept: (command) => {
        const current = jamRef.current, p = playerRef.current;
        if (!current || !p) return false;
        const control = canControl(current);
        const notYours = () => deny("You can only change songs you added.");
        const notAllowed = () => deny(current.isHost ? "You can’t do that right now." : "Only the host can control playback in this Jam.");
        switch (command.action) {
          case "volume": case "speed": case "sing": case "sleep": case "dsp": case "format": case "state": return false;
          case "toggle": case "pause": case "resume": {
            const want = command.action === "toggle" ? !p.state.playing : command.action === "resume";
            if (p.state.slept && !want) return true;
            // The Jam plays on already, so this only brings this device back to where it is.
            if (want && current.playback.playing) { void local({ action: "resume" }); return true; }
            if (!control) return notAllowed();
            commandLock.current = Date.now() + 1500;
            void local({ action: want ? "resume" : "pause" });
            void post({ action: want ? "play" : "pause", positionMs: p.state.time });
            return true;
          }
          case "seek": {
            if (!control) {
              // The scrubber already moved; snap the local player (and its bar) back to the Jam's real position.
              const now = Date.now();
              const expected = expectedPositionMs(current.playback, clock.current.now(now), p.state.duration);
              lock.current = seekLock(now, expected);
              window.dispatchEvent(new Event("mint:seek-refused"));
              void local({ action: "seek", value: expected });
              return notAllowed();
            }
            lock.current = seekLock(Date.now(), command.value);
            void local(command);
            void post({ action: "seek", positionMs: Math.round(command.value) });
            return true;
          }
          case "next": if (!control) return notAllowed(); void post({ action: "next" }); return true;
          case "previous": {
            if (!control) return notAllowed();
            if (p.state.time > 3000) { lock.current = seekLock(Date.now(), 0); void local({ action: "seek", value: 0 }); void post({ action: "seek", positionMs: 0 }); }
            else void post({ action: "previous" });
            return true;
          }
          case "skip": {
            if (!control) return notAllowed();
            const target = entryAt(command.queueId);
            if (target) void post({ action: "jump", entryId: target.entryId });
            return true;
          }
          case "play": case "collection": case "items": {
            if (command.action === "items" && !command.items.length) return control ? true : notAllowed();
            if (!control && !canAdd(current)) return notAllowed();
            if (!control && command.action === "play" && command.item.type === "track") { queueTrack(current.id, command.item.id, false); return true; }
            void playIntoJam(current.id, command as PlayCommand, control);
            return true;
          }
          case "add-to-queue": case "next-in-queue": {
            if (!canAdd(current)) return deny("The host hasn’t allowed guests to add songs.");
            if (command.item.type === "track") {
              queueTrack(current.id, command.item.id, command.action === "next-in-queue");
              return true;
            }
            void loadCollection(itemCollection(command.item), new AbortController().signal)
              .then((tracks) => tracks.length ? addSongs(current.id, tracks.map((track) => track.id), command.action === "next-in-queue")
                : toast.current("There’s nothing to add there.", "neutral"))
              .catch((error: unknown) => fail(error, "That couldn’t be added to the Jam."));
            return true;
          }
          case "remove": {
            const target = entryAt(command.queueId);
            if (!target) return true;
            if (!canEdit(current, target, userId)) return notYours();
            void apiRef.current.remove(target.entryId);
            return true;
          }
          case "move": {
            const target = entryAt(command.queueId), before = entryAt(command.before);
            if (!target || !before) return true;
            const move = jamMove(current, userId, target.entryId, before.entryId, command.after);
            if (!move) return notYours();
            void apiRef.current.move(move.entryId, move.toIndex);
            return true;
          }
          case "clear": {
            if (!control) return notAllowed();
            cleared.current = { id: current.id, trackIds: current.queue.slice(playingIndex(current) + 1).map((entry) => entry.trackId) };
            void jamQueue(current.id, { op: "clear" }).then((result) => applyView(result.view, result)).catch((error) => fail(error, "The queue couldn’t be cleared."));
            return true;
          }
          case "restore": {
            const songs = cleared.current;
            cleared.current = null;
            if (songs?.id !== current.id) return true;
            void (async () => {
              try {
                for (const trackIds of idBatches(songs.trackIds, JAM_MAX_SONGS)) {
                  const result = await jamQueue(current.id, { op: "add", trackIds });
                  applyView(result.view, result);
                }
              } catch (error) { fail(error, "Those songs couldn’t be brought back."); }
            })();
            return true;
          }
          default: return deny(blocked);
        }
      },
    });
    return () => jamBridge.register(null);
  }, [applyView, fail, local, post, userId, queueTrack, addSongs, playIntoJam]);

  useEffect(() => {
    jamBridge.setBadge(jam ? { active: true, name: jam.name, members: jam.members.length, canControl: canControl(jam), canAdd: canAdd(jam), reactions: jam.members.length > 1 ? jam.reactions ?? [] : [] }
      : null);
  }, [jam]);
  useEffect(() => () => jamBridge.setBadge(null), []);

  return <JamContext.Provider value={api}>{children}<JamPanel /></JamContext.Provider>;
}
