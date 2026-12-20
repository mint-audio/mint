"use client";

import { createContext, useContext, useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore, type ReactNode, type RefObject } from "react";
import type { PlaybackView } from "@mint/core/events";
import { createDeviceQueue } from "@mint/client/device-queue";
import { sleepTime } from "@mint/client/sleep";
import { useRealtime, useRealtimeStatus } from "@/components/realtime";
import { useToast } from "@/components/ui/toast";
import {
  chooseAccountPlayback, deviceIsOnline, deviceQueueEdits, isQueueCommand, shownPlaybackSeconds,
  type AccountDeviceSnapshot,
} from "@/lib/account-playback";
import { createReportStore, SCRUB_FRESH_MS, serverClock } from "@/lib/playback-sync";
import { playAlong } from "@/lib/play-along";
import { controlDevice, editDeviceQueue, getLocalDeviceId, listConnectableDevices, previewDevicePosition, readDeviceQueue } from "@/lib/device-client";
import { playerItemSchema, type PlayerCommand, type PlayerItem, type PlayerState } from "@/lib/player-protocol";

export interface AccountPlayback {
  deviceId: string;
  deviceName: string;
  here: boolean;
  /** For another device, `queue` holds only the songs after the current one. */
  state: PlayerState;
  queueStatus: "ready" | "loading" | "failed";
  scrubMs: number | null;
  control: (command: PlayerCommand) => Promise<boolean>;
  preview: (milliseconds: number | null) => void;
}

async function fetchSongs(ids: string[]): Promise<PlayerItem[]> {
  const response = await fetch("/api/player/items", {
    method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ ids }),
  });
  if (!response.ok) throw new Error("Songs could not load.");
  const body = await response.json();
  return (body.items as unknown[]).flatMap((item) => { const parsed = playerItemSchema.safeParse(item); return parsed.success ? [parsed.data] : []; });
}
const deviceQueue = createDeviceQueue<PlayerItem>({ read: readDeviceQueue, songs: fetchSongs, send: editDeviceQueue });

interface Report {
  id: string;
  name: string;
  playing: boolean;
  time: number;
  duration: number;
  volume: number;
  shuffle: boolean;
  repeat: 0 | 1 | 2;
  trackId: string | null;
  sleepAt?: number | null;
  scrubbing: boolean;
  reportedAt: number;
  along?: boolean;
  startedAt?: number | null;
  nextId?: string | null;
}

function snapshotReport(device: AccountDeviceSnapshot): Report {
  return {
    id: device.id, name: device.name, playing: device.state.playing, time: device.state.time, duration: device.state.duration,
    volume: device.state.volume, shuffle: device.state.shuffle, repeat: device.state.repeat, trackId: device.state.trackId, sleepAt: device.state.sleepAt,
    scrubbing: false, reportedAt: Date.parse(device.lastSeenAt),
    along: device.state.along, startedAt: device.state.startedAt, nextId: device.state.nextId,
  };
}

function eventReport(event: PlaybackView): Report {
  return {
    id: event.deviceId, name: event.deviceName, playing: event.playing, time: event.time, duration: event.duration,
    volume: event.volume, shuffle: event.shuffle, repeat: event.repeat, trackId: event.trackId, sleepAt: event.sleepAt, scrubbing: event.scrubbing,
    reportedAt: Date.parse(event.reportedAt), along: event.along, startedAt: event.startedAt, nextId: event.nextId,
  };
}

const Account = createContext<AccountPlayback | null>(null);
/** The device this account plays on: this tab or another one. */
export const useAccountPlayback = () => useContext(Account);

/** `remote` always holds the other device that is playing, for commands given outside the player. */
export function AccountPlaybackProvider({ state, enabled, remote, children }: {
  state: PlayerState; enabled: boolean; remote: RefObject<AccountPlayback | null>; children: ReactNode;
}) {
  const account = useDevicePlayback(state.playing, state.time, enabled);
  useLayoutEffect(() => { remote.current = account && !account.here ? account : null; });
  return <Account.Provider value={account}>{children}</Account.Provider>;
}

/** Keeps another device's queue fresh while it is on screen. */
export function useFreshDeviceQueue(mirror: AccountPlayback | null, shown: boolean) {
  const id = shown ? mirror?.deviceId : undefined, song = mirror?.state.track?.id, ready = mirror?.queueStatus === "ready";
  useEffect(() => {
    if (!id) return;
    const load = () => { if (document.visibilityState !== "hidden") void deviceQueue.refresh(id); };
    load();
    const timer = setInterval(load, ready ? 4000 : 1500);
    return () => clearInterval(timer);
  }, [id, song, ready]);
}

function useDevicePlayback(playingHere: boolean, localTimeMs: number, enabled: boolean): AccountPlayback | null {
  // Playing along, this browser shows and controls the device that leads.
  const localPlaying = playingHere && !playAlong.device;
  const { showToast } = useToast();
  useSyncExternalStore(deviceQueue.subscribe, deviceQueue.version, deviceQueue.version);
  const [reports, setReports] = useState<Report[]>([]);
  // Reports live in a ref so each arrival is judged against the latest one, whatever React has rendered.
  const store = useRef(createReportStore<Report>());
  const [now, setNow] = useState(() => Date.now());
  const [localId, setLocalId] = useState<string | null>(null);
  const live = useRealtimeStatus() === "live";
  const [loadedTrack, setTrack] = useState<PlayerItem | null>(null);
  const [pin, setPin] = useState<{ id: string; ms: number; at: number; landed: boolean } | null>(null);
  const refusedAt = useRef(0);
  // A refused seek (e.g. a Jam guest without control) must not keep showing the scrubbed position.
  useEffect(() => {
    const release = () => { refusedAt.current = Date.now(); setPin(null); };
    window.addEventListener("mint:seek-refused", release);
    return () => window.removeEventListener("mint:seek-refused", release);
  }, []);
  const [stick, setStick] = useState<string | null>(null);
  // A play, pause or chosen song shields the UI from reports that were in flight before the command landed.
  const optimistic = useRef<{ id: string; playing: boolean; trackId?: string; at: number } | null>(null);
  // While the volume moves, one change travels at a time; whatever the slider has reached by then goes next.
  const volume = useRef<{ id: string; value: number; until: number; sending: boolean } | null>(null);
  const serverNow = serverClock.now(now);
  const devices = reports.filter((report) => deviceIsOnline(report.reportedAt, serverNow)).map((report) => ({
    id: report.id, name: report.name, online: true, lastSeenAt: new Date(report.reportedAt).toISOString(),
    state: { playing: report.playing, along: report.along, trackId: report.trackId, time: report.time, duration: report.duration, volume: report.volume, shuffle: report.shuffle, repeat: report.repeat },
  }));
  const chosen = chooseAccountPlayback(devices, localId, localPlaying, stick);
  const nextStick = localPlaying ? null : chosen?.id ?? null;
  if (nextStick !== stick) setStick(nextStick);
  const report = reports.find((item) => item.id === (localPlaying ? localId : chosen?.id));
  const trackId = report?.trackId ?? null;
  const track = trackId ? deviceQueue.song(trackId) ?? loadedTrack : null;
  const scrubbing = !!report?.scrubbing && serverNow - report.reportedAt < SCRUB_FRESH_MS;
  const pinActive = pin !== null && now - pin.at < 4000;

  const ingest = (next: Report, snapshot: boolean) => {
    playAlong.hear(next);
    const now = Date.now(), moved = volume.current;
    if (moved?.id === next.id && (moved.sending || now < moved.until)) next = { ...next, volume: moved.value };
    if (store.current.ingest(next, snapshot, now, serverClock.now(now))) setReports([...store.current.reports.values()]);
  };

  // Events carry playback; the list fills in what a lost connection missed, so it can be slow while the stream is up.
  const steady = live && localId !== null, listed = useRef(0);
  useEffect(() => {
    if (!enabled) return;
    let cancelled = false;
    const load = () => {
      if (document.visibilityState === "hidden" && !playAlong.on) return;
      void listConnectableDevices().then((rows) => {
        if (cancelled) return;
        // Without the stream nothing else says that a device has gone quiet.
        setNow(listed.current = Date.now());
        for (const row of rows as unknown as AccountDeviceSnapshot[]) ingest(snapshotReport(row), true);
      }).catch(() => undefined).finally(() => setLocalId(getLocalDeviceId()));
    };
    // Knowing this device's own id starts this again, right after an answer.
    if (Date.now() - listed.current > 1000) load();
    const timer = setInterval(load, steady ? 10_000 : 3000);
    document.addEventListener("visibilitychange", load);
    return () => { cancelled = true; clearInterval(timer); document.removeEventListener("visibilitychange", load); };
  }, [enabled, steady]);

  useRealtime((event) => {
    if (!enabled) return;
    if (event.type !== "playback") return;
    setLocalId(getLocalDeviceId());
    const next = eventReport(event.data);
    if (!Number.isFinite(next.reportedAt)) return;
    serverClock.observe(next.reportedAt, Date.now());
    const hold = optimistic.current;
    if (hold && hold.id === next.id && Date.now() - hold.at < 900 && !next.scrubbing &&
      (next.playing !== hold.playing || hold.trackId && next.trackId !== hold.trackId)) return;
    ingest(next, false);
    setNow(Date.now());
  });

  // Another device's position advances with `now`, this one's with the player; scrub and pin windows also need it to expire.
  const ticking = enabled && !!report && ((report.id !== localId && report.playing && !report.scrubbing) || scrubbing || pinActive);
  useEffect(() => {
    if (!ticking) return;
    const timer = setInterval(() => setNow(Date.now()), 200);
    return () => clearInterval(timer);
  }, [ticking, report?.id]);

  useEffect(() => {
    if (!enabled || !trackId) return;
    let cancelled = false;
    void fetchSongs([trackId]).then(([song]) => { if (song && !cancelled) setTrack(song); }).catch(() => undefined);
    return () => { cancelled = true; };
  }, [enabled, trackId]);

  if (!enabled || !report || !trackId) return null;
  const here = report.id === localId;
  if (!here && !chosen) return null;
  const seconds = shownPlaybackSeconds({ ...report, scrubbing }, serverNow);
  if (scrubbing && now - refusedAt.current > 3000 && (pin?.id !== report.id || pin.ms !== seconds * 1000 || pin.at !== now)) {
    setPin({ id: report.id, ms: seconds * 1000, at: now, landed: false });
  }
  // The pin covers only the gap before the engine reaches the scrubbed position; once it has, the engine leads again.
  const pinned = pin?.id === report.id && pinActive && !pin.landed;
  if (pinned && !scrubbing && Math.abs(localTimeMs - pin.ms) <= 1500) setPin({ ...pin, landed: true });
  const held = pinned && Math.abs(localTimeMs - pin.ms) > 1500 ? pin.ms : null;
  const queue = here ? null : deviceQueue.view(report.id, trackId);
  const state: PlayerState = {
    playing: report.playing, time: seconds * 1000, duration: (report.duration || (track?.duration ?? 0) / 1000) * 1000, volume: report.volume,
    shuffle: report.shuffle, repeat: report.repeat, track, sleepAt: report.sleepAt,
    queue: queue?.items.filter((item) => item.position > queue.index).map((item) => ({ ...item.track, queueId: String(item.position) })) ?? [],
    queueTotal: queue ? queue.total - queue.index - 1 : 0, queueOffset: queue ? queue.index + 1 : 0,
  };
  return {
    deviceId: report.id,
    deviceName: report.name,
    here,
    state,
    queueStatus: deviceQueue.failed(report.id) ? "failed" : queue ? "ready" : "loading",
    scrubMs: here ? held : scrubbing ? seconds * 1000 : null,
    preview: (milliseconds) => {
      previewDevicePosition(report.id, milliseconds === null ? null : milliseconds / 1000);
    },
    control: async (command) => {
      const edit = (patch: Partial<Report>) => {
        store.current.edit(report.id, patch, serverClock.now());
        setReports([...store.current.reports.values()]);
      };
      const settled = shownPlaybackSeconds(report, serverClock.now());
      const queueEdits = deviceQueueEdits(command, queue), queueEdit = queueEdits[0];
      if (isQueueCommand(command) && !queueEdit) {
        showToast("item" in command && !command.item.queueId ? `Add songs one at a time while ${report.name} is playing.` : "The queue changed. Try again.", "error");
        return false;
      }
      if (command.action === "volume") {
        const before = volume.current, sending = before?.id === report.id && before.sending;
        const moved = volume.current = { id: report.id, value: command.value, until: Number.POSITIVE_INFINITY, sending: true };
        edit({ volume: command.value, time: settled });
        setNow(Date.now());
        if (sending) return true;
        let sent = -1;
        try {
          while (volume.current?.id === report.id && volume.current.value !== sent) {
            sent = volume.current.value;
            await controlDevice(report.id, "volume", sent);
          }
          return true;
        } catch (failure) {
          showToast(failure instanceof Error ? failure.message : "The volume could not change.", "error");
          return false;
        } finally {
          const last = volume.current ?? moved;
          if (last.id === report.id) volume.current = { ...last, sending: false, until: Date.now() + 900 };
        }
      }
      let held: typeof optimistic.current = null;
      if (command.action === "toggle" || command.action === "pause" || command.action === "resume") {
        const playing = command.action === "toggle" ? !report.playing : command.action === "resume";
        held = { id: report.id, playing, at: Date.now() };
        edit({ playing, time: settled });
      } else if (command.action === "seek") {
        // Until the device reports a position near this one, its older in-flight reports are ignored.
        store.current.expectSeek(report.id, report.trackId, command.value / 1000, Date.now());
        edit({ time: command.value / 1000 });
      } else if (queueEdit?.action === "play") {
        held = { id: report.id, playing: true, trackId: queueEdit.trackId, at: Date.now() };
        edit({ trackId: queueEdit.trackId, time: 0, duration: 0, playing: true });
      }
      setNow(Date.now());
      // Keep the optimistic value until the other device confirms, so stale reports can't snap it back.
      const inFlight = held ? { ...held, at: Number.POSITIVE_INFINITY } : null;
      if (inFlight) optimistic.current = inFlight;
      try {
        if (queueEdit) await Promise.all(queueEdits.map((edit) => deviceQueue.edit(report.id, edit)));
        else if (command.action === "toggle") await controlDevice(report.id, report.playing ? "pause" : "play");
        else if (command.action === "pause" || command.action === "resume") await controlDevice(report.id, command.action === "resume" ? "play" : "pause");
        else if (command.action === "next" || command.action === "previous") await controlDevice(report.id, command.action);
        else if (command.action === "seek") await controlDevice(report.id, "seek", command.value / 1000);
        else if (command.action === "shuffle") {
          edit({ shuffle: !report.shuffle, time: settled });
          await controlDevice(report.id, "shuffle", report.shuffle ? 0 : 1);
        } else if (command.action === "repeat") {
          const repeat = (report.repeat + 1) % 3 as 0 | 1 | 2;
          edit({ repeat, time: settled });
          await controlDevice(report.id, "repeat", repeat);
        } else if (command.action === "sleep") {
          edit({ sleepAt: sleepTime(command.value), time: settled });
          await controlDevice(report.id, "sleep", command.value);
        } else return false;
        return true;
      } catch (failure) {
        if (queueEdit) showToast(failure instanceof Error ? failure.message : "The queue could not change.", "error");
        if (command.action === "seek") store.current.cancelSeek(report.id);
        if (command.action === "sleep") {
          edit({ sleepAt: report.sleepAt });
          showToast(failure instanceof Error ? failure.message : "The sleep timer could not be set.", "error");
        }
        return false;
      } finally {
        if (inFlight && optimistic.current === inFlight) optimistic.current = { ...inFlight, at: Date.now() };
      }
    },
  };
}
