import { useEffect, useRef } from "react";
import { AppState, Platform } from "react-native";
import NetInfo from "@react-native-community/netinfo";
import type { Client, ScreenProps, Track } from "../../types";
import { alongFor, heardAt, leaveAlong } from "../devices/along";
import { phoneName } from "../devices/name";
import type { NativePlayer } from "../player/engine";
import { remote } from "../player/remote";
import { deviceQueueEntry, type DeviceQueueEdit } from "../../../../../packages/client/src/device-queue.ts";
import { lockScreen } from "../devices/lockScreen";

export type Context = { id: string; revision: number; offset: number; position: number; total: number; shuffle: boolean };

export type Page = { context: Context; items: (Track & { queueId: string })[] };

export type Handoff = {
  queue: string[]; currentIndex: number; position: number; playing: boolean;
  shuffle: boolean; repeat: number; queueContext?: Context | null; sleepAt?: number | null;
};

export type Command =
  | { action: "play" | "next" | "previous" | "clear" }
  | { action: "pause"; expected?: { trackId: string | null; index: number; contextId: string | null; revision: number | null } }
  | { action: "seek" | "volume" | "shuffle" | "repeat" | "sleep" | "along"; value: number }
  | { action: "queue"; trackIds: string[]; currentIndex: number }
  | { action: "queue-edit"; edit: DeviceQueueEdit | { action: "remove"; entryId: string } | { action: "move"; entryId: string; before: string } }
  | { action: "handoff"; handoff: Handoff };

export type Envelope = { id: string; deviceId: string; sequence: number; expiresAt: string; command: Command };

export type Registration = { id: string; token: string; name?: string };

export type Device = {
  id: string; name: string; online: boolean; lastSeenAt: string;
  state: { queueLength: number; volume: number; playing: boolean; time: number; duration: number; trackId: string | null;
    shuffle: boolean; repeat: number; sleepAt?: number | null; along?: boolean; startedAt?: number | null; nextId?: string | null };
};

export const base = "/api/devices";

export const sleep = (ms: number) => new Promise<void>(resolve => setTimeout(resolve, ms));

export const message = (error: unknown) => error instanceof Error ? error.message : "Device control failed.";

export let local: {
  client: Client; id: string;
  send(destinationId: string): Promise<void>;
  /** Plays a queue on another device; `sameQueue` keeps the shared queue this phone already mirrors. */
  start(destinationId: string, queue: Track[], index: number, sameQueue: boolean): Promise<unknown>;
} | undefined;

export const localId = (client: Client) => local?.client === client ? local.id : undefined;

export async function confirmed(client: Client, path: string, body: unknown) {
  const { id, expiresAt } = await client.request<{ id: string; expiresAt: string }>(base + path, "POST", body);
  const deadline = Math.min(Date.now() + 20000, Date.parse(expiresAt));
  while (Date.now() < deadline) {
    // The server answers as soon as the other player confirms (or after 10 s), so there is no polling delay.
    const { status, error } = await client.request<{ status: string; error?: string }>(`${base}/commands/${id}?wait=1`);
    if (status === "succeeded") return id;
    if (status === "expired" || status === "failed") throw new Error(error || "Device command failed.");
  }
  throw new Error("The player did not respond in time.");
}

const PREVIEW_MS = 80;
let previewed = 0, previewAt = 0, previewTimer: ReturnType<typeof setTimeout> | undefined;
/** Shows a dragged playhead on every device. Ending the drag sends nothing: the seek and the device's report settle it. */
export function previewPosition(client: Client, id: string, time: number | null) {
  const waiting = previewTimer !== undefined;
  clearTimeout(previewTimer);
  previewTimer = undefined;
  const post = () => {
    previewed = Date.now();
    previewTimer = undefined;
    void client.request(`${base}/${id}/position`, "POST", { time: previewAt, scrubbing: true }).catch(() => {});
  };
  // The end of a quick drag may still be waiting its turn; the others must hear it to accept the seek.
  if (time === null) { if (waiting) post(); return; }
  previewAt = time;
  const wait = PREVIEW_MS - (Date.now() - previewed);
  if (wait > 0) previewTimer = setTimeout(post, wait); else post();
}

export async function control(client: Client, id: string, action: string, value?: number, body?: object) {
  if (action === "move") {
    if (!local || local.client !== client) throw new Error("This player is still connecting.");
    return local.send(id);
  }
  if (action === "receive") {
    const commandId = await confirmed(client, "/transfer", { destinationId: id });
    await confirmed(client, "/complete-transfer", { commandId });
    return;
  }
  await confirmed(client, `/${id}/commands`, { action, value, ...body });
}

/** How long a phone that stopped playing in the background still answers other devices. */
const REACHABLE_MS = 10 * 60_000;

export type SyncProps = Pick<ScreenProps, "client" | "player" | "offline" | "notify">;

export function useDeviceSync({ client, player, offline, notify }: SyncProps) {
  const latest = useRef({ player: player as NativePlayer, notify });
  latest.current = { player: player as NativePlayer, notify };
  // Wakes a command that is waiting for the audio engine. Android pauses timers while the app is in the
  // background, so waiting on a timer alone would leave remote commands unanswered there.
  const waiters = useRef(new Set<() => void>());
  const report = useRef<() => void>(undefined);
  /** When this phone last played. It outlives a lost connection, which starts the effect below again. */
  const usedAt = useRef(0);
  useEffect(() => {
    for (const wake of waiters.current) wake();
    waiters.current.clear();
    report.current?.();
  });
  useEffect(() => {
    if (offline) return;
    let stopped = false, receiver: Registration | undefined, sequence = 0;
    let timer: ReturnType<typeof setTimeout>, previousQueue = "", lastError = "";
    let polling = false, lastTime = 0, lastAt = 0, retried = false;
    let page: Page | undefined, lastSync = 0, syncedQueue = "", syncing = false;
    const current = () => latest.current.player, along = alongFor(client);
    /** Whether other devices can reach this phone. Android keeps the app running for its paused song; iOS does not. */
    function reachable() {
      const p = current();
      if (p.playing || p.loading) { usedAt.current = Date.now(); return true; }
      return AppState.currentState === "active" || lockScreen.shown || (Platform.OS === "android" && Date.now() - usedAt.current < REACHABLE_MS);
    }
    // A long queue is only read again when it changes, not at every report.
    let ids: { of?: readonly Track[]; queue: string[] } = { queue: [] };
    function state() {
      const p = current();
      if (p.queue !== ids.of) ids = { of: p.queue, queue: p.queue.map(track => track.id) };
      const { queue } = ids;
      const currentIndex = queue.length ? p.index : 0;
      const time = Math.max(0, p.position || 0);
      const duration = Math.max(0, p.duration || (p.current?.duration ?? 0) / 1000);
      const context = page && page.context.shuffle === p.shuffle && page.items.length === queue.length &&
        page.items.every((item, i) => item.id === queue[i]) ? page.context : undefined;
      return {
        queue, currentIndex, trackId: queue[currentIndex] ?? null, time, duration,
        playing: p.playing, volume: p.volume, shuffle: p.shuffle, repeat: p.repeat, sleepAt: p.sleepAt ?? null,
        endsAt: p.playing && duration > 0 ? Date.now() + (duration - time) * 1000 / p.speed : null,
        along: along.device, with: along.person, startedAt: p.at && p.speed === 1 ? along.startedAt(receiver?.id ?? null, heardAt(p), p.playing) : null,
        queueContext: context && { ...context, position: context.offset + currentIndex },
        queueEntryIds: context && page?.items.map(item => item.queueId),
      };
    }

    // Mirror a changed queue to idle peers. Never echo incoming handoffs or start another player.
    async function syncIdle(device: Registration, identity: string) {
      const snapshot = state();
      // Nor a Jam's songs, which are everyone's.
      if (!snapshot.playing || !snapshot.queue.length || snapshot.along || snapshot.with || remote.inJam) return;
      const changed = identity !== syncedQueue;
      if (!changed && Date.now() - lastSync < 15000) return;
      lastSync = Date.now();
      const peers = await client.request<Device[]>(base);
      if (stopped || receiver !== device || !current().playing || current().current?.id !== snapshot.trackId) return;
      const total = snapshot.queueContext?.total ?? snapshot.queue.length;
      const targets = peers.filter(peer => peer.id !== device.id && peer.online && !peer.state.playing &&
        (!peer.state.queueLength || (changed && (peer.state.trackId !== snapshot.trackId || peer.state.queueLength !== total))));
      syncedQueue = identity;
      await Promise.allSettled(targets.map(peer => client.request(`${base}/${device.id}/handoff`, "POST", {
        token: device.token, destinationId: peer.id, state: { ...snapshot, playing: false, endsAt: null },
      })));
    }

    async function send(destinationId: string) {
      if (remote.inJam) throw new Error("Leave the Jam to move the music.");
      const source = receiver, before = state();
      if (!source || !before.queue.length) throw new Error("Choose a song on this device first.");
      await confirmed(client, `/${source.id}/handoff`, {
        token: source.token, destinationId, state: before,
      });
      if (stopped || !before.playing || !current().playing) return;
      const now = state();
      if (now.currentIndex !== before.currentIndex || now.queue.join() !== before.queue.join())
        throw new Error("The song changed during the move. Pause one of the devices.");
      current().toggle();
      // The timer moved along with the music.
      current().sleepUntil(null);
    }

    const start = (destinationId: string, queue: Track[], index: number, sameQueue: boolean) => {
      const source = receiver, now = state();
      if (!source) throw new Error("This player is still connecting.");
      const shared = sameQueue ? now : { ...now, queue: queue.map(track => track.id), queueContext: undefined, queueEntryIds: undefined };
      return confirmed(client, `/${source.id}/handoff`, { token: source.token, destinationId, state: {
        ...shared, currentIndex: index, trackId: queue[index].id, time: 0, duration: (queue[index].duration ?? 0) / 1000,
        playing: true, endsAt: null, sleepAt: null, queueContext: shared.queueContext && { ...shared.queueContext, position: shared.queueContext.offset + index },
      } });
    };
    const change = () => new Promise<void>(resolve => {
      const done = () => { clearTimeout(timeout); waiters.current.delete(done); resolve(); };
      const timeout = setTimeout(done, 60);
      waiters.current.add(done);
    });

    async function deliver(device: Registration, envelope: Envelope) {
      const { id, command, expiresAt } = envelope;
      const valid = () => !stopped && receiver === device && Date.now() < Date.parse(expiresAt);
      if (!valid() || envelope.deviceId !== device.id || envelope.sequence <= sequence) return;
      sequence = envelope.sequence;
      const check = () => { if (!valid()) throw new Error("Device command expired."); };
      async function items(ids: string[]) {
        const result: Track[] = [];
        for (let i = 0; i < ids.length; i += 5000) {
          const data = await client.request<{ items: Track[] }>("/api/player/items", "POST", { ids: ids.slice(i, i + 5000) });
          check();
          result.push(...data.items);
        }
        if (ids.length !== result.length || result.some((item, i) => item.id !== ids[i])) throw new Error("Some songs are unavailable.");
        return result;
      }
      let error: string | undefined, startingHandoff = false;
      try {
        const p = current(), before = state();
        // It would put its own songs right back.
        if (remote.inJam && (["queue", "handoff"].includes(command.action) || command.action === "pause" && command.expected)) throw new Error("That phone is in a Jam.");
        // Asked for something else from another device, it stops playing along with a member.
        if (along.person && !["play", "pause", "volume", "sleep", "along"].includes(command.action)) leaveAlong(client, p);
        switch (command.action) {
          case "pause": {
            const expected = command.expected, context = before.queueContext;
            if (expected && (expected.trackId !== before.trackId || expected.index !== (context?.position ?? before.currentIndex)
              || expected.contextId !== (context?.id ?? null) || expected.revision !== (context?.revision ?? null)))
              throw new Error("Playback changed during the move.");
            if (p.playing) p.toggle();
            // The music moved to another device, and its sleep timer went along.
            if (expected) p.sleepUntil(null);
            break;
          }
          case "play": if (!p.playing) p.toggle(); break;
          case "next": case "previous": if (!remote.press(command.action)) p[command.action](); break;
          case "clear": page = undefined; p.clear(); break;
          case "seek": p.seek(command.value); break;
          case "volume": p.configure({ volume: command.value }); break;
          case "shuffle": p.configure({ shuffle: !!command.value }); break;
          case "repeat": p.configure({ repeat: command.value }); break;
          case "sleep": p.sleep?.(command.value); break;
          case "along":
            if (!command.value) { if (along.on) leaveAlong(client, p); break; }
            if (remote.inJam) throw new Error("That phone is in a Jam.");
            if (p.playing && !along.on) p.toggle();
            if (p.slept) p.sleepUntil(null);
            along.join();
            break;
          case "queue": {
            const tracks = await items(command.trackIds);
            page = undefined;
            if (!tracks.length) p.clear();
            else p.transfer(tracks, command.currentIndex, tracks[command.currentIndex]?.id === before.trackId ? before.time : 0, p.playing);
            break;
          }
          case "queue-edit": {
            const context = before.queueContext, edit = command.edit, offset = context?.offset ?? 0;
            const at = "index" in edit ? deviceQueueEntry(before.queue, offset, edit.index, edit.trackId) : -1;
            if (edit.action === "play") p.select(at);
            else if (context) {
              const entries = before.queueEntryIds!;
              const entry = (index: number) => {
                if (!entries[index]) throw new Error("The queue changed. Try again.");
                return entries[index];
              };
              const shared = edit.action === "append" ? { action: "append", trackIds: [edit.trackId], next: !!edit.next }
                : edit.action === "clear" || !("index" in edit) ? edit
                : { action: edit.action, entryId: entry(at), ...(edit.action === "move" && { before: entry(edit.before - offset) }) };
              const updated = await client.request<Page>(`/api/player/queue/${context.id}`, "POST", {
                revision: context.revision, currentId: before.queueEntryIds?.[p.index],
                edit: shared,
              });
              check();
              page = updated;
              const index = updated.context.position - updated.context.offset;
              if (!updated.items.length) p.clear();
              else p.replace(updated.items, index);
            } else if (edit.action === "append") p.enqueue((await items([edit.trackId]))[0], edit.next);
            else if (edit.action === "clear") p.clearUpcoming?.();
            else if ("index" in edit) {
              // "Before" counts places as they were; taking the song out first shifts the ones after it.
              if (edit.action === "move") p.move(at, edit.before > edit.index ? edit.before - 1 : edit.before);
              else p.remove(at);
            }
            else throw new Error("This player cannot edit that queue.");
            break;
          }
          case "handoff": {
            const target = command.handoff, context = target.queueContext;
            const next = context ? await client.request<Page>(`/api/player/queue/${context.id}?position=${context.position}`) : undefined;
            const tracks = next?.items ?? await items(target.queue);
            check();
            const index = next ? next.context.position - next.context.offset : target.currentIndex;
            if (context?.revision !== next?.context.revision || tracks[index]?.id !== target.queue[target.currentIndex])
              throw new Error("Queue changed during the move.");
            if (!target.playing && (current().playing || current().loading)) throw new Error("Local playback is active.");
            page = next;
            if (target.playing && along.on) { along.leave(); p.follow(null); }
            p.configure({ shuffle: target.shuffle, repeat: target.repeat });
            startingHandoff = target.playing;
            p.transfer(tracks, index, target.position, target.playing);
            if (target.sleepAt) p.sleepUntil(target.sleepAt);
            break;
          }
          default: throw new Error("Unsupported player action.");
        }
        // Wait for the audio engine, not just the request to start playback.
        const deadline = Math.min(Date.now() + 8000, Date.parse(expiresAt) - 500);
        do {
          await change();
          check();
          const now = current();
          if ((command.action === "play" && !now.playing) || (command.action === "pause" && now.playing)) continue;
          if (command.action === "along" && command.value && !now.playing && (along.leading || !along.found)) continue;
          if (command.action === "handoff") {
            const target = command.handoff;
            if (now.current?.id !== target.queue[target.currentIndex] || now.playing !== target.playing ||
              Math.abs(now.position - target.position) > 5 || now.repeat !== target.repeat || now.shuffle !== target.shuffle) continue;
          }
          break;
        } while (Date.now() < deadline);
        if (Date.now() >= deadline) throw new Error("The player did not confirm playback.");
      } catch (reason) {
        error = message(reason).slice(0, 500);
        if (command.action === "along" && along.on) leaveAlong(client, current());
        if (startingHandoff && command.action === "handoff" && current().loading &&
          current().current?.id === command.handoff.queue[command.handoff.currentIndex]) current().toggle();
      }
      if (valid()) await client.request(`${base}/${device.id}/ack`, "POST", {
        token: device.token, id, sequence: envelope.sequence, success: !error, error, state: state(),
      });
    }

    const disconnect = (device: Registration) => client.request(`${base}/${device.id}/disconnect`, "POST", { token: device.token }).catch(() => {});
    async function poll() {
      polling = true;
      try {
        if (!reachable()) return;
        if (!receiver) {
          const name = phoneName(client);
          const registration = await client.request<Registration>(base, "POST", { name, kind: "native", state: state() });
          if (stopped) { void disconnect(registration); return; }
          receiver = registration;
          local = { client, id: receiver.id, send, start };
          previousQueue = "";
          sequence = 0;
          // Older servers register every device as “Web player”.
          if (registration.name !== name) await client.request(`${base}/${receiver.id}/rename`, "POST", { name });
        }
        const { queue, ...playback } = state(), identity = JSON.stringify(queue);
        lastTime = playback.time; lastAt = Date.now();
        const result = await client.request<{ command: Envelope | null }>(`${base}/${receiver.id}/poll`, "POST", {
          // Long poll: commands from other devices arrive at once, also while music plays in the background.
          token: receiver.token, wait: true, state: identity === previousQueue ? playback : { ...playback, queue },
        });
        previousQueue = identity;
        if (result.command) {
          await deliver(receiver, result.command);
          if (result.command.command.action === "handoff" || result.command.command.action === "queue") {
            const now = state();
            syncedQueue = `${JSON.stringify(now.queue)}:${now.currentIndex}`;
          }
        } else if (!stopped && !syncing && playback.playing) {
          syncing = true;
          void syncIdle(receiver, `${identity}:${playback.currentIndex}`)
            .catch(() => { /* Reconcile on the next heartbeat. */ })
            .finally(() => { syncing = false; });
        }
        lastError = "";
        retried = false;
      } catch (reason) {
        if (stopped) return;
        const status = (reason as { status?: number }).status;
        if (receiver && (status === 404 || status === 403)) {
          receiver = undefined;
          local = undefined;
        } else if (lastError !== message(reason)) {
          lastError = message(reason);
          latest.current.notify(lastError);
        }
      } finally {
        polling = false;
        // Android pauses timers behind the lock screen, so a phone in the background asks again without one.
        const now = !lastError ? current().playing || AppState.currentState !== "active" && reachable()
          : AppState.currentState !== "active" && !retried && reachable();
        if (stopped) { /* Signed out or offline. */ }
        else if (now) { retried = !!lastError; void Promise.resolve().then(poll); }
        else if (lastError) timer = setTimeout(poll, 3000);
        else timer = setTimeout(poll, AppState.currentState === "active" ? 0 : 1800);
      }
    }
    void poll();
    const resume = AppState.addEventListener("change", now => {
      if (now === "active" && !polling) { clearTimeout(timer); void poll(); }
    });
    // Wi-Fi to mobile data behind the lock screen: no timer would try again there.
    const network = NetInfo.addEventListener(now => {
      if (now.isConnected && lastError && !polling) { clearTimeout(timer); void poll(); }
    });
    // While the long poll waits, report local changes (play, pause, skip, seek) the moment the player changes.
    let reported = "", pushing = false;
    report.current = () => {
      reachable();
      const device = receiver;
      if (!device || pushing || stopped) return;
      const { queue, ...playback } = state();
      const signature = JSON.stringify([playback.trackId, playback.playing, playback.currentIndex, queue.length, queue.slice(playback.currentIndex, playback.currentIndex + 200).join(), playback.queueContext?.revision, playback.shuffle, playback.repeat, Math.round(playback.volume), along.on, playback.startedAt === null, playback.sleepAt]);
      // A jump in the playhead is a seek on this phone; other devices should follow it at once too.
      const jumped = Math.abs(playback.time - lastTime - (playback.playing ? (Date.now() - lastAt) / 1000 * current().speed : 0)) > 1.5;
      if (signature === reported && (!jumped || current().loading)) return;
      const first = !reported;
      reported = signature;
      if (first) return;
      lastTime = playback.time; lastAt = Date.now();
      pushing = true;
      const identity = JSON.stringify(queue);
      void client.request<{ command: Envelope | null }>(`${base}/${device.id}/poll`, "POST", {
        token: device.token, wait: false, state: identity === previousQueue ? playback : { ...playback, queue },
      }).then(result => { previousQueue = identity; if (result.command) return deliver(device, result.command); })
        .catch(() => { /* The long poll reports on its next round. */ })
        .finally(() => { pushing = false; report.current?.(); });
    };
    return () => {
      stopped = true;
      report.current = undefined;
      resume.remove();
      network();
      clearTimeout(timer);
      if (receiver) void disconnect(receiver);
      if (local?.client === client) local = undefined;
    };
  }, [client, offline]);
}
