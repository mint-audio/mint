"use client";

import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { featureHostPath, type FeatureHost } from "@mint/client/features";
import { createHost, type Host, type HostChip, type HostLine, type HostPerson, type HostReport, type HostView } from "@mint/client/host";
import { apps } from "@/browser/features/apps";
import { featureRequest, useHost } from "@/browser/features/api";
import { useLikes } from "@/components/app/likes-store";
import type { SteadyState } from "@/components/app/player";
import { listen, recognitionAvailable, HostVoices, speechAvailable, unlockSpeech, type Listener, type Speech } from "@/lib/host/voice";
import { hostStore, type HostStore } from "@/lib/host/store";
import { useJamBadge } from "@/lib/jam-bridge";
import type { NativePlayer } from "@/lib/native-player";
import type { PlayerCommand, PlayerItem, PlayerState } from "@/lib/player-protocol";

export type HostOrb = "idle" | "listening" | "thinking" | "speaking";
export type HostSheet = "prompt" | "menu" | "commentary" | "persona" | null;
export type Commentary = "intro" | "quiet";

export interface HostApi {
  host: FeatureHost; active: boolean; open: boolean; orb: HostOrb; caption: string; transcript: string; message: string; set: string;
  sheet: HostSheet; setSheet: (sheet: HostSheet) => void;
  chips: readonly HostChip[]; person: HostPerson | undefined; people: readonly HostPerson[]; previewing: string | null;
  commentary: Commentary; setCommentary: (mode: Commentary) => void;
  canListen: boolean; canSpeak: boolean;
  openHost: () => void; closeHost: () => void; endSession: () => void;
  /** Without a wish the host picks. */ ask: (wish?: string | { chip: string }) => void;
  beginListen: () => void; endListen: () => void;
  setPerson: (id: string) => void; previewPerson: (id: string) => void;
  state: SteadyState; command: (command: PlayerCommand) => Promise<boolean>;
}

const Context = createContext<HostApi | null>(null);
/** Whoever hosts the music; null where no plugin does. */
export const useHosting = () => useContext(Context);

type Song = PlayerItem;
type Runtime = { runner: Host<Song>; voices: HostVoices; store: HostStore };
const DUCK = .2;
const NOBODY: HostView = { active: false, busy: false, line: "", said: 0, message: "", set: "", person: undefined, people: [], chips: [] };
const nothing = () => () => undefined, nobody = () => NOBODY;

export function HostProvider({ engine, state, steady, command, memberId, children }: {
  engine: { current: NativePlayer | null }; state: PlayerState; steady: SteadyState; command: (command: PlayerCommand) => Promise<boolean>; memberId: string; children: ReactNode;
}) {
  const host = useHost();
  const [open, setOpen] = useState(false);
  const [talking, setTalking] = useState<"listening" | "speaking" | null>(null);
  const [caption, setCaption] = useState("");
  const [transcript, setTranscript] = useState("");
  const [notice, setNotice] = useState("");
  const [sheet, setSheet] = useState<HostSheet>(null);
  const [previewing, setPreviewing] = useState<string | null>(null);

  const speech = useRef<Speech | null>(null);
  const ramp = useRef<ReturnType<typeof setInterval> | null>(null);
  const level = useRef(1);
  const listener = useRef<Listener | null>(null);
  const captionTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const opening = useRef(false);

  const duck = useCallback((target: number, ms = 350) => {
    if (ramp.current) clearInterval(ramp.current);
    const from = level.current, started = performance.now();
    ramp.current = setInterval(() => {
      const t = Math.min(1, (performance.now() - started) / ms);
      level.current = from + (target - from) * (t * t * (3 - 2 * t));
      engine.current?.duck(level.current);
      apps.duck(level.current);
      if (t >= 1 && ramp.current) { clearInterval(ramp.current); ramp.current = null; }
    }, 30);
  }, [engine]);
  const hush = useCallback(() => {
    speech.current?.cancel(); speech.current = null;
    if (captionTimer.current) clearTimeout(captionTimer.current);
  }, []);
  const quiet = useCallback(() => { hush(); duck(1, 200); setTalking(null); setCaption(""); }, [duck, hush]);

  const say = useCallback(async (voices: HostVoices, line: HostLine, person: HostPerson) => {
    hush();
    setCaption(line.text); setTalking("speaking"); duck(DUCK);
    const current = speech.current = voices.speak(line, person), started = Date.now(), { length } = line.text;
    const wait = (ms: number) => new Promise<true>((resolve) => setTimeout(() => resolve(true), ms));
    // A browser without any voice shows what it would say for as long as it takes to read.
    if (!await Promise.race([current.done, wait(length * 95 + 5000)])) await wait(Math.min(9000, length * 55 + 1500) - (Date.now() - started));
    if (speech.current !== current) return;
    speech.current = null;
    duck(1, 700);
    setTalking((now) => now === "speaking" ? null : now);
    captionTimer.current = setTimeout(() => setCaption(""), 8000);
  }, [duck, hush]);

  const calls = useRef({ command, say });
  useEffect(() => { calls.current = { command, say }; });
  const feature = host?.feature;
  const runtime = useMemo<Runtime | null>(() => {
    if (!host) return null;
    const store = hostStore(host.feature, memberId), voices = new HostVoices(host);
    return { store, voices, runner: createHost<Song>({
      name: host.name, early: true, read: store.read, write: store.write, before: store.before,
      ask: (body) => featureRequest(featureHostPath(host.feature), "POST", body),
      play: (songs) => calls.current.command({ action: "items", items: songs, index: 0, paused: false }),
      async enqueue(songs) { for (const item of songs) await calls.current.command({ action: "add-to-queue", item }); },
      speak: (line, person) => void calls.current.say(voices, line, person), prepare: (line, person) => voices.prepare(line, person),
    }) };
  // The plugin's page for voices and its name don't change while it is open.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [feature, memberId, host?.voices?.page]);
  useEffect(() => runtime ? () => { runtime.runner.end(); runtime.voices.end(); quiet(); listener.current?.abort(); listener.current = null; setOpen(false); setSheet(null); } : undefined, [runtime, quiet]);

  const runner = runtime?.runner, view = useSyncExternalStore(runner?.subscribe ?? nothing, runner?.snapshot ?? nobody, nobody);
  const commentary = useSyncExternalStore(runtime?.store.subscribe ?? nothing, () => runtime?.store.commentary() ?? "intro", () => "intro" as const);
  const likes = useLikes(), jam = useJamBadge().active;

  const report = useMemo<HostReport<Song>>(() => {
    const { track, queue, queueOffset, time, duration, playing } = state, index = track ? Math.max(0, queue.findIndex(({ queueId, id }) => track.queueId ? queueId === track.queueId : id === track.id)) : 0;
    const coming = queue.slice(index + 1);
    return { current: track ?? undefined, coming, index: queueOffset + index, time, duration, playing, failed: !!state.failed, slept: !!state.slept,
      over: !coming.length && !playing && !!track && duration > 0 && time >= duration - 800, offline: false, downloads: NONE, liked: likes.ids, jam, spoken: commentary === "intro" };
  }, [state, likes.ids, jam, commentary]);
  useEffect(() => { runner?.observe(report); }, [runner, report]);

  useEffect(() => () => { hush(); listener.current?.abort(); if (ramp.current) clearInterval(ramp.current); engine.current?.duck(1); apps.duck(1); }, [engine, hush]);
  // Who there is is asked when somebody wants to see it.
  const looking = open || !!sheet;
  useEffect(() => { if (looking) void runner?.meet(); }, [looking, runner]);

  // Without a wish, the music is really mixed if another plugin has a set of its own ready, and the host says what is
  // coming. In a Jam everybody shares one queue, so there it plays a set of songs.
  const playSet = useCallback(async () => {
    if (!runtime || !host?.sets || jam) return false;
    const { runner, voices, store } = runtime, set = await apps.dj(3000);
    if (!set) return false;
    runner.end(); quiet(); setNotice(""); setSheet(null); setOpen(false);
    if (store.commentary() === "quiet") return true;
    const line = await runner.intro(set).catch(() => undefined), { person } = runner.snapshot();
    if (line && person && apps.get().playing?.now.playing) void say(voices, line, person);
    return true;
  }, [runtime, host?.sets, jam, quiet, say]);

  const ask = useCallback((wish?: string | { chip: string }) => {
    setNotice(""); setTranscript("");
    void (async () => {
      if (wish === undefined && await playSet()) return;
      setSheet(null); hush(); duck(1, 200); setTalking(null);
      await runner?.ask(wish);
    })();
  }, [duck, hush, playSet, runner]);

  const openHost = useCallback(() => {
    if (!runtime) return;
    const { runner, voices } = runtime;
    unlockSpeech();
    voices.warm(runner.snapshot().people);
    void runner.meet().then(() => voices.warm(runner.snapshot().people));
    if (runner.snapshot().active) { setOpen(true); return; }
    // A set of another plugin's is on already, so this is somebody with a wish.
    if (apps.get().playing) { setSheet("prompt"); return; }
    if (opening.current) return;
    opening.current = true;
    void playSet().then((plays) => { if (plays) return; setNotice(""); setOpen(true); runner.open(); }).finally(() => { opening.current = false; });
  }, [playSet, runtime]);
  const closeHost = useCallback(() => { setOpen(false); setSheet(null); }, []);
  const endSession = useCallback(() => { runner?.end(); quiet(); setNotice(""); setSheet(null); setOpen(false); }, [quiet, runner]);

  const canListen = typeof window !== "undefined" && recognitionAvailable();
  const beginListen = useCallback(() => {
    if (!recognitionAvailable() || !window.isSecureContext) {
      setSheet("prompt");
      setNotice(window.isSecureContext ? "Voice requests aren't supported in this browser. Type your request instead." : "The microphone needs HTTPS. Type your request instead.");
      return;
    }
    hush(); listener.current?.abort(); setNotice(""); setTranscript(""); setTalking("listening"); duck(DUCK);
    listener.current = listen(runner?.snapshot().person?.voice.listen ?? "en-US", {
      onText: setTranscript,
      onEnd: (final, error) => {
        listener.current = null; duck(1, 500); setTalking(null);
        if (error && error !== "no-speech" && error !== "aborted") { setSheet("prompt"); setNotice(error === "not-allowed" ? "Microphone access was blocked." : `The ${host?.name} couldn't hear that. Try typing.`); return; }
        if (final) ask(final); else setNotice("I didn't catch that.");
      },
    });
    if (!listener.current) { duck(1, 300); setTalking(null); setSheet("prompt"); }
  }, [ask, duck, host?.name, hush, runner]);
  const endListen = useCallback(() => { listener.current?.stop(); }, []);

  const setPerson = useCallback((id: string) => { runner?.choose(id); }, [runner]);
  const setCommentary = useCallback((mode: Commentary) => { runtime?.store.talk(mode); if (mode === "quiet") quiet(); }, [quiet, runtime]);
  const previewPerson = useCallback((id: string) => {
    if (!runtime) return;
    if (previewing === id) { hush(); duck(1, 200); setPreviewing(null); return; }
    const { runner, voices } = runtime, person = runner.snapshot().people.find((one) => one.id === id);
    if (!person) return;
    unlockSpeech(); hush(); setPreviewing(id); duck(DUCK);
    let current: Speech | null = null, gone = false;
    const asking: Speech = speech.current = { cancel: () => { gone = true; current?.cancel(); }, done: Promise.resolve(true) };
    void runner.preview(id).then(async (line) => {
      if (!line || gone) return;
      current = voices.speak(line, person);
      await Promise.race([current.done, new Promise((resolve) => setTimeout(resolve, 9000))]);
    }).catch(() => undefined).then(() => {
      if (speech.current === asking) { speech.current = null; duck(1, 500); }
      setPreviewing((value) => value === id ? null : value);
    });
  }, [duck, hush, previewing, runtime]);

  const orb: HostOrb = talking ?? (view.busy ? "thinking" : "idle"), message = notice || view.message;
  const { active, set, chips, person, people } = view;
  const canSpeak = speechAvailable();
  const api = useMemo<HostApi | null>(() => host && {
    host, active, open, orb, caption, transcript, message, set, sheet, setSheet, chips, person, people, previewing, commentary, setCommentary, canListen, canSpeak,
    openHost, closeHost, endSession, ask, beginListen, endListen, setPerson, previewPerson, state: steady, command,
  }, [host, active, open, orb, caption, transcript, message, set, sheet, chips, person, people, previewing, commentary, setCommentary, canListen, canSpeak,
    openHost, closeHost, endSession, ask, beginListen, endListen, setPerson, previewPerson, steady, command]);
  return <Context.Provider value={api}>{children}</Context.Provider>;
}
const NONE: readonly Song[] = [];
