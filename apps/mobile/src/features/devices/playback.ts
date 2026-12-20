// One account, one player. While music plays on another device, this hook swaps the phone's player for that device's:
// the mini player, Now Playing, lyrics and queue show it, and every control acts on it. Screens never need to know.
import { useEffect, useMemo, useRef, useState } from "react";
import { AppState } from "react-native";
import { chooseAccountPlayback, deviceIsOnline, shownPlaybackSeconds } from "../../../../web/src/lib/account-playback";
import { createReportStore, SCRUB_FRESH_MS, serverClock } from "../../../../web/src/lib/playback-sync";
import { createDeviceQueue, deviceQueueMoveAfter, type DeviceQueueEdit } from "../../../../../packages/client/src/device-queue.ts";
import { sleepTime } from "../../../../../packages/client/src/sleep.ts";
import type { Client, Track } from "../../types";
import type { NativePlayer } from "../player/engine";
import { base, control, local, localId, message, previewPosition, type Device } from "../settings/sync";
import { remote as remoteButtons } from "../player/remote";
import { alongFor, besideMember, usePlayAlong } from "./along";
import { openRealtime } from "./realtime";
import { useDeviceLockScreen } from "./lockScreen";

type Report = {
  id: string; name: string; playing: boolean; time: number; duration: number; volume: number;
  shuffle: boolean; repeat: number; trackId: string | null; sleepAt?: number | null; scrubbing: boolean; reportedAt: number;
  along?: boolean; startedAt?: number | null; nextId?: string | null;
};
type Expectation = { id: string; until: number; met(report: Report): boolean };

/** How long a device has to confirm a command before its own reports win again. */
const CONFIRM_MS = 4000;

const pageIsUuid = (tracks: Track[]) => tracks.every(track => /^[\da-f-]{36}$/i.test(track.id));

type Props = { client: Client; player: NativePlayer; offline: boolean; notify(text: string): void };

export function useDevicePlayback(props: Props): { player: NativePlayer; devices?: Device[] } {
  const active = useShownPlayback(props);
  useDeviceLockScreen(props.client, active.player);
  return active;
}

function useShownPlayback({ client, player, offline, notify }: Props): { player: NativePlayer; devices?: Device[] } {
  const store = useRef(createReportStore<Report>()).current;
  const [devices, setDevices] = useState<Device[]>();
  const [, setRevision] = useState(0);
  const [live, setLive] = useState(false);
  const tracks = useRef(new Map<string, Track>()).current;
  const stick = useRef<string | null>(null);
  const expected = useRef<Expectation>(undefined);
  const draw = () => setRevision(n => n + 1);
  const deviceQueue = useRef<ReturnType<typeof createDeviceQueue<Track>>>(undefined);
  deviceQueue.current ??= createDeviceQueue<Track>({
    read: id => client.request(`${base}/${id}/queue`),
    songs: async ids => (await client.request<{ items: Track[] }>("/api/player/items", "POST", { ids })).items,
    send: (id, edit) => control(client, id, "queue-edit", undefined, { edit }),
  });
  const remote = deviceQueue.current;
  useEffect(() => remote.subscribe(draw), [remote]);

  const ingest = useRef((next: Report, snapshot: boolean) => {
    const now = Date.now(), wait = expected.current;
    alongFor(client).hear(next);
    if (wait?.id === next.id) {
      // Reports sent before the command landed describe the past; showing them makes buttons flicker.
      if (now < wait.until && !next.scrubbing && !wait.met(next)) return;
      if (wait.met(next)) expected.current = undefined;
    }
    if (store.ingest(next, snapshot, now, serverClock.now(now))) draw();
  }).current;

  const refresh = useRef(async () => {
    const asked = serverClock.now();
    const list = await client.request<Device[]>(base);
    for (const device of list) {
      const { state } = device;
      ingest({ id: device.id, name: device.name, scrubbing: false, reportedAt: Date.parse(device.lastSeenAt), playing: state.playing,
        time: state.time, duration: state.duration, volume: state.volume, shuffle: state.shuffle, repeat: state.repeat, trackId: state.trackId, sleepAt: state.sleepAt,
        along: state.along, startedAt: state.startedAt, nextId: state.nextId }, true);
    }
    // A closed player disappears from the list; do not keep showing it until it times out.
    for (const [id, report] of store.reports) {
      if (report.reportedAt < asked && !list.some(device => device.id === id)) store.reports.delete(id);
    }
    setDevices(list);
  }).current;

  useEffect(() => {
    if (offline) return;
    return openRealtime(client, event => {
      const reportedAt = Date.parse(event.reportedAt);
      if (!Number.isFinite(reportedAt)) return;
      serverClock.observe(reportedAt, Date.now());
      ingest({ id: event.deviceId, name: event.deviceName, playing: event.playing, time: event.time, duration: event.duration,
        volume: event.volume, shuffle: event.shuffle, repeat: event.repeat, trackId: event.trackId, sleepAt: event.sleepAt, scrubbing: event.scrubbing, reportedAt,
        along: event.along, startedAt: event.startedAt, nextId: event.nextId }, false);
    }, setLive, () => notify("Someone asked to join. Open Mint in a browser to let them in."),
      () => alongFor(client).device);
  }, [client, offline, ingest, notify]);

  // Events carry playback; the list only adds and removes devices, so it can be slow while the stream is up.
  useEffect(() => {
    if (offline) return;
    const load = () => { if (AppState.currentState === "active") void refresh().catch(() => {}); };
    load();
    const timer = setInterval(load, live ? 10_000 : 3000);
    return () => clearInterval(timer);
  }, [offline, live, refresh]);

  const here = localId(client) ?? null;
  const now = serverClock.now();
  usePlayAlong(client, player, here, offline, refresh);
  // Playing along, this phone shows and controls the device that leads.
  const busy = (player.playing || player.loading) && !alongFor(client).device;
  const online = [...store.reports.values()].filter(report => deviceIsOnline(report.reportedAt, now)).map(report => ({
    id: report.id, online: true, lastSeenAt: new Date(report.reportedAt).toISOString(), state: report,
  }));
  const chosen = offline ? null : chooseAccountPlayback(online, here, busy, stick.current);
  stick.current = busy ? null : chosen?.id ?? null;
  const report = chosen?.state;
  const trackId = report?.trackId ?? undefined;

  const version = remote.version(), away = report?.id;
  const view = useMemo(() => {
    const found = away && trackId ? remote.view(away, trackId) : null;
    return found?.items[0]?.position === found?.index ? found : null;
  }, [remote, version, away, trackId]);
  useEffect(() => {
    if (!away || offline) return;
    const load = () => { if (AppState.currentState === "active") void remote.refresh(away); };
    load();
    const timer = setInterval(load, view ? 8000 : 2000);
    return () => clearInterval(timer);
  }, [remote, away, trackId, offline, !view]);

  // Until its queue has loaded, show the copy that idle phones already hold.
  const held = player.queue[player.index]?.id === trackId ? player.index : player.queue.findIndex(track => track.id === trackId);
  const queue = useMemo(() => view ? view.items.map(({ track, position }) => ({ ...track, order: position })) : player.queue, [view, player.queue]);
  const index = view ? 0 : held;
  const track = trackId ? queue[index] ?? tracks.get(trackId) : undefined;
  useEffect(() => {
    if (!trackId || track) return;
    let active = true;
    void client.request<{ items: Track[] }>("/api/player/items", "POST", { ids: [trackId] }).then(({ items }) => {
      if (!active || !items[0]) return;
      if (tracks.size > 50) tracks.clear();
      tracks.set(trackId, items[0]);
      draw();
    }).catch(() => { /* Shown once the next song or reconnect succeeds. */ });
    return () => { active = false; };
  }, [client, trackId, !track, tracks]);

  const ticking = !!report?.playing && !report.scrubbing;
  useEffect(() => {
    if (!ticking) return;
    // Behind the lock screen a slow tick is enough, to notice a device that is gone.
    let ticks = 0;
    const timer = setInterval(() => { if (AppState.currentState === "active" || ++ticks % 20 === 0) draw(); }, 500);
    return () => clearInterval(timer);
  }, [ticking]);

  const volumes = useRef<{ busy: boolean; next?: number }>({ busy: false }).current;

  const mirrored = useMemo(() => {
    if (!report || !trackId) return null;
    const { id, name } = report;
    const position = () => {
      const latest = store.reports.get(id) ?? report;
      return shownPlaybackSeconds(latest, serverClock.now());
    };
    /** Show the result at once, then send it. A device that refuses puts the old state back. */
    async function act(patch: Partial<Report>, met: (report: Report) => boolean, run: () => Promise<unknown>) {
      const before = store.reports.get(id);
      const wait = { id, met, until: Date.now() + CONFIRM_MS };
      expected.current = wait;
      store.edit(id, { time: position(), ...patch }, serverClock.now());
      draw();
      try { await run(); }
      catch (error) {
        if (expected.current === wait) expected.current = undefined;
        store.cancelSeek(id);
        if (before) store.reports.set(id, before);
        draw();
        notify(message(error));
      }
    }
    const send = (action: string, value?: number) => () => control(client, id, action, value);
    const start = (queue: Track[], to: number, sameQueue: boolean) => {
      const next = queue[to];
      if (!next) return;
      if (!pageIsUuid(queue) || !local || local.client !== client) return notify("This song isn’t ready for other devices yet.");
      tracks.set(next.id, next);
      const run = () => local!.start(id, queue, to, sameQueue);
      void act({ trackId: next.id, time: 0, duration: (next.duration ?? 0) / 1000, playing: true },
        item => item.trackId === next.id && item.playing, run);
    };
    const skip = (to: number, action: string) => {
      const next = index >= 0 ? queue[to] : undefined;
      const was = trackId;
      void act(next ? { trackId: next.id, time: 0, duration: (next.duration ?? 0) / 1000 } : {},
        item => item.trackId !== was || queue.length === 1, send(action));
    };
    const edit = (...changes: DeviceQueueEdit[]) => {
      if (!view) return notify(`The queue on ${name} is still loading.`);
      for (const change of changes) void remote.edit(id, change).catch(error => notify(message(error)));
    };
    const place = (i: number) => {
      const row = view?.items[i];
      return row ? { index: row.position, trackId: row.track.id } : { index: -1, trackId: "" };
    };
    const controls: Partial<NativePlayer> = {
      toggle() {
        const playing = !(store.reports.get(id) ?? report).playing;
        void act({ playing }, item => item.playing === playing, send(playing ? "play" : "pause"));
      },
      next: () => skip(index + 1, "next"),
      previous() {
        if (position() > 3) void act({ time: 0 }, item => item.time < 4, send("previous"));
        else skip(index - 1, "previous");
      },
      seek(seconds) {
        store.expectSeek(id, trackId, seconds, Date.now());
        void act({ time: seconds }, () => true, send("seek", seconds));
      },
      preview(seconds) { previewPosition(client, id, seconds); },
      configure(settings) {
        const { volume, shuffle, repeat, ...rest } = settings;
        if (Object.keys(rest).length) player.configure(rest);
        if (shuffle !== undefined) void act({ shuffle }, item => item.shuffle === shuffle, send("shuffle", shuffle ? 1 : 0));
        if (repeat !== undefined) void act({ repeat }, item => item.repeat === repeat, send("repeat", repeat));
        if (volume !== undefined) {
          store.edit(id, { volume, time: position() }, serverClock.now());
          draw();
          volumes.next = volume;
          // One volume change travels at a time; whatever the finger has reached by then goes next.
          if (!volumes.busy) void (async () => {
            volumes.busy = true;
            try {
              while (volumes.next !== undefined) {
                const value = volumes.next;
                volumes.next = undefined;
                await control(client, id, "volume", value);
              }
            } catch (error) { notify(message(error)); }
            finally { volumes.busy = false; }
          })();
        }
      },
      sleep: report.sleepAt === undefined ? undefined : choice => {
        const sleepAt = sleepTime(choice), before = report.sleepAt;
        void act({ sleepAt }, item => item.sleepAt === sleepAt || item.sleepAt !== before, send("sleep", choice));
      },
      play: (queue, to = 0) => start(queue, to, false),
      mix: undefined,
      select(to) {
        const next = queue[to];
        if (!view || !next) return start(player.queue, to, true);
        void act({ trackId: next.id, time: 0, duration: (next.duration ?? 0) / 1000, playing: true },
          item => item.trackId === next.id && item.playing, () => remote.edit(id, { action: "play", ...place(to) }));
      },
      enqueue(next, playNext) {
        if (!pageIsUuid([next])) return notify("This song isn’t ready for other devices yet.");
        void remote.edit(id, { action: "append", trackId: next.id, next: !!playNext }).catch(error => notify(message(error)));
      },
      remove: i => edit({ action: "remove", ...place(i) }),
      move(i, to) {
        edit(...(to < i ? [{ action: "move" as const, ...place(i), before: place(to).index }] : to > i ? deviceQueueMoveAfter(place(i), place(to)) : []));
      },
      clearUpcoming: () => edit({ action: "clear" }),
      restore: undefined,
      clear: () => void control(client, id, "clear").catch(error => notify(message(error))),
    };
    return { controls, position };
    // The queue and report supply the values the controls act on.
  }, [report, trackId, index, queue, view, client, notify]);

  // On this phone's own lock screen while it plays along.
  const lead = useRef(mirrored);
  lead.current = mirrored;
  const { on: following, person } = alongFor(client), own = useRef(player);
  own.current = player;
  useEffect(() => !following ? undefined : remoteButtons.onLead(command =>
    person ? besideMember(client, own.current)[command]() : lead.current?.controls[command]?.()), [following, person, client]);

  if (!report || !mirrored) {
    const mine = here, own = alongFor(client).person ? besideMember(client, player) : player;
    return { devices, player: mine ? { ...own, preview: seconds => previewPosition(client, mine, seconds) } : own };
  }
  const scrubbing = report.scrubbing && now - report.reportedAt < SCRUB_FRESH_MS;
  return { devices, player: {
    ...player, ...mirrored.controls, device: { id: report.id, name: report.name },
    queue: index >= 0 ? queue : track ? [{ ...track, order: 0 }] : [], index: Math.max(0, index),
    queueLeft: view ? view.total - view.index - 1 : undefined,
    queueStatus: view || held >= 0 ? undefined : remote.failed(report.id) ? "failed" : "loading",
    current: track, playing: report.playing, loading: !track,
    position: shownPlaybackSeconds({ ...report, scrubbing }, now),
    duration: report.duration || (track?.duration ?? 0) / 1000,
    volume: report.volume, shuffle: report.shuffle, repeat: report.repeat, sleepAt: report.sleepAt, slept: undefined,
  } };
}
