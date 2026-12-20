import {
  deviceCommandSchema, deviceStateSchema, confirmsHandoff,
  matchesDevicePlayback,
  type DeviceCommand, type DeviceCommandEnvelope, type DeviceHandoff, type DeviceState,
} from "@mint/core/devices";
import { playbackSource } from "@mint/client/devices";
import type { DeviceQueueEdit } from "@mint/client/device-queue";

import { deviceName, saveDeviceName } from "./device-name";
import { createOutage, unanswered } from "./outage";

export { playbackSource } from "@mint/client/devices";

type DeviceMemory = Pick<Storage, "getItem" | "setItem" | "removeItem">;
type BridgeOptions = {
  memberId: string;
  getState: () => DeviceState;
  execute: (command: DeviceCommand, signal?: AbortSignal) => Promise<void>;
  applyHandoff: (handoff: DeviceHandoff, signal?: AbortSignal) => Promise<void>;
  error: (message: string) => void;
  /** Background trouble that mends itself; the listener isn't told. */
  quiet?: (error: unknown) => void;
  fetcher?: typeof fetch;
  name?: string;
  pollMs?: number;
  /** A Jam decides what plays here, so music is neither moved in nor out. */
  inJam?: () => boolean;
  /** Keep idle devices on the same queue as this one. On by default. */
  syncQueue?: boolean;
  /** Remembers this tab's device across refresh. Defaults to sessionStorage in the browser. */
  storage?: DeviceMemory | null;
};
function tabStore(): DeviceMemory | null {
  try { return typeof sessionStorage === "undefined" ? null : sessionStorage; }
  catch { return null; }
}
export type DeviceBridge = {
  readonly deviceId: string | null;
  dispose: () => void;
  handoffTo: (destinationId: string) => Promise<void>;
};
let activeBridge: DeviceBridge | null = null;
let scrubHold: { time: number; until: number } | null = null;
/** The devices as last listed. It only says when a look at them can be skipped; music goes by a fresh list. */
let latest: { at: number; rows: ConnectableDevice[] } | null = null;
export const getLocalDeviceId = () => activeBridge?.deviceId ?? null;
export function handoffToDevice(id: string) {
  if (!activeBridge) return Promise.reject(new Error("This browser is still connecting. Try again in a moment."));
  return activeBridge.handoffTo(id);
}
const message = (error: unknown) => error instanceof Error ? error.message : "Device control failed.";
const pause = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));
const playbackIdentity = (state: DeviceState) => JSON.stringify([state.trackId, state.queueContext ?? state.queue, state.queueContext?.position ?? state.currentIndex, state.playing]);

export function startDeviceBridge(options: BridgeOptions): DeviceBridge {
  const load = options.fetcher ?? fetch;
  let stopped = false, suspended = false, running = false, device: { id: string; token: string } | null = null;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let inFlight: AbortController | null = null;
  let executing: AbortController | null = null;
  let lastId = "", lastSequence = 0, handoffBusy = false, reported = "", lastQueue = "";
  let knownName: string | undefined, polls = 0, namedBy = 0;
  const seen = new Set<string>(), outage = createOutage();
  const storage = options.storage === undefined ? tabStore() : options.storage;
  const storageKey = `mint:device:${options.memberId}`;
  function disconnect(receiver: { id: string; token: string }) {
    if (storage?.getItem(storageKey) === receiver.id) storage.removeItem(storageKey);
    void request(`/${receiver.id}/disconnect`, { token: receiver.token }, undefined, true).catch((error) => options.quiet?.(error));
  }

  function report(error: unknown) {
    const text = message(error);
    if (!stopped && text !== reported) { reported = text; options.error(text); }
  }
  function quiet(error: unknown) {
    const text = `quiet: ${message(error)}`;
    if (text !== reported) { reported = text; options.quiet?.(error); }
  }
  async function request<T>(path: string, value?: unknown, signal?: AbortSignal, keepalive = false): Promise<T> {
    const response = await load(`/api/devices${path}`, {
      method: value === undefined ? "GET" : "POST", cache: "no-store", credentials: "same-origin", signal, keepalive,
      ...(value === undefined ? {} : { headers: { "content-type": "application/json" }, body: JSON.stringify(value) }),
    });
    const result = await response.json().catch(() => ({}));
    if (!response.ok) {
      const error = new Error(typeof result.error === "string" ? result.error : "Device service did not respond.");
      Object.assign(error, { status: response.status });
      throw error;
    }
    return result as T;
  }
  // Steady playback publishes the UTC instant it would end, so listeners anchor to this device's clock rather than report latency.
  function state() {
    const parsed = deviceStateSchema.parse(options.getState());
    // While the local playhead is being dragged (and until the engine catches up) report the dragged time, not the stale engine time.
    if (scrubHold && Date.now() < scrubHold.until && Math.abs(parsed.time - scrubHold.time) > 1.5) parsed.time = scrubHold.time;
    else scrubHold = null;
    const endsAt = !scrubHold && parsed.playing && parsed.duration > 0 ? Math.round(Date.now() + (parsed.duration - parsed.time) * 1000) : null;
    return { ...parsed, endsAt };
  }
  type Registration = { id: string; token: string; name?: string };
  async function connect(): Promise<Registration> {
    const saved = storage?.getItem(storageKey);
    if (saved) {
      try { return await request<Registration>(`/${saved}/resume`, {}); }
      catch (error) {
        const status = (error as { status?: number }).status;
        if (status !== 404 && status !== 409) throw error;
        storage?.removeItem(storageKey);
      }
    }
    const created = request<Registration>("", { name: options.name ?? deviceName(), state: state() }).then((registration) => {
      storage?.setItem(storageKey, registration.id);
      return registration;
    });
    return created;
  }

  async function deliver(envelope: DeviceCommandEnvelope) {
    if (!device || stopped) return;
    if (envelope.deviceId !== device.id || seen.has(envelope.id) || envelope.sequence <= lastSequence) {
      throw new Error("Rejected a repeated or misdirected device command.");
    }
    seen.add(envelope.id);
    lastSequence = envelope.sequence;
    if (seen.size > 100) seen.delete(seen.values().next().value!);
    const remaining = Date.parse(envelope.expiresAt) - Date.now();
    if (!Number.isFinite(remaining) || remaining <= 0) throw new Error("A device command expired before delivery.");
    const command = deviceCommandSchema.parse(envelope.command);
    if (command.action === "pause" && command.expected && !matchesDevicePlayback(state(), command.expected)) {
      await request(`/${device.id}/ack`, { token: device.token, id: envelope.id, sequence: envelope.sequence,
        success: false, error: "The song changed during the move. Pause one of the devices.", state: state() });
      return;
    }
    const controller = new AbortController();
    // An idle device being kept on the same queue: nobody here asked for it.
    const unasked = command.action === "handoff" && !command.handoff.playing;
    executing = controller;
    const deadline = setTimeout(() => controller.abort(new Error("Device command expired.")), remaining);
    let success = false, error: string | undefined;
    try {
      if (options.inJam?.() && (command.action === "handoff" || command.action === "queue" || command.action === "pause" && command.expected)) {
        throw new Error("That device is in a Jam.");
      }
      // Queues other devices send in are not local edits, so they must not be echoed back.
      const incoming = command.action === "handoff" || command.action === "queue";
      if (incoming) applying = true;
      try {
        if (command.action === "handoff") await options.applyHandoff(command.handoff, controller.signal);
        else await options.execute(command, controller.signal);
      } finally { if (incoming) { applying = false; syncedIdentity = syncIdentity(state()); } }
      controller.signal.throwIfAborted();
      const confirmed = state();
      if (command.action === "handoff") {
        const target = command.handoff;
        if (!confirmsHandoff(confirmed, target)) {
          throw new Error("The other device did not start. The music stays where it is.");
        }
      }
      success = true;
    } catch (failure) {
      error = message(failure);
      if (!unasked) report(failure);
    } finally { clearTimeout(deadline); executing = null; }
    if (!stopped) {
      await request(`/${device.id}/ack`, {
        token: device.token, id: envelope.id, sequence: envelope.sequence, success, error, state: state(),
      });
    }
  }

  async function pollOnce(wait: boolean, controller: AbortController) {
    if (!device) {
      const registration = await connect();
      // Another device counts its commands from the start.
      if (registration.id !== lastId) { lastId = registration.id; lastSequence = 0; }
      device = registration; knownName = registration.name;
      if (stopped || suspended) { disconnect(device); device = null; return false; }
    }
    const snapshot = state(), queueIdentity = JSON.stringify(snapshot.queue);
    const { queue, ...playback } = snapshot, poll = ++polls;
    const result = await request<{ command: DeviceCommandEnvelope | null; name?: string }>(`/${device.id}/poll`,
      { token: device.token, wait, state: queueIdentity === lastQueue ? playback : { ...playback, queue } },
      // The server answers within ten seconds. After sleep or a network change a dead connection never does.
      AbortSignal.any([controller.signal, AbortSignal.timeout(30_000)]));
    lastQueue = queueIdentity;
    lastSignature = signature(snapshot); lastTime = snapshot.time; lastAt = Date.now();
    // Another device renamed this one. A long poll answers with the name from when it began, so a later poll wins, and
    // only a change counts: a second tab may still have the old name.
    if (result.name && poll > namedBy) {
      if (knownName && result.name !== knownName) saveDeviceName(result.name);
      knownName = result.name; namedBy = poll;
    }
    if (result.command) await deliver(result.command);
    reported = ""; outage.over();
    return true;
  }
  function failure(error: unknown) {
    if (stopped) return;
    const status = (error as { status?: number }).status;
    // A signed-out session stays disconnected. A missing device is forgotten so the next
    // heartbeat can register once; a rejected token resumes the saved device instead.
    if (status === 401) {
      stopped = true; device = null; report(error);
      if (typeof window !== "undefined") window.dispatchEvent(new Event("mint:session-expired"));
    }
    else if (status === 404) { device = null; storage?.removeItem(storageKey); }
    else if (status === 403) device = null;
    // The next poll tries again by itself; a fetch that never got through is a TypeError.
    else if (error instanceof TypeError || status !== undefined && unanswered(status)) { if (outage.lasted()) quiet(error); }
    else quiet(error);
  }
  // The long poll holds the connection so commands arrive instantly, and the next one opens as soon as it ends: a
  // pause between them would be added to any command sent meanwhile. A quick report goes out
  // whenever local playback changes so other devices never wait for the next heartbeat.
  async function tick() {
    if (stopped || suspended || running) return;
    running = true;
    const controller = new AbortController();
    inFlight = controller;
    let connected = false;
    try { connected = await pollOnce(options.pollMs === undefined, controller); }
    catch (error) { failure(error); }
    finally {
      inFlight = null;
      running = false;
      if (!stopped && !suspended) timer = setTimeout(tick, options.pollMs ?? (connected ? 0 : 1500));
    }
  }
  let pushing = false;
  async function pushNow() {
    if (stopped || suspended || pushing || !device) return;
    pushing = true;
    try { await pollOnce(false, new AbortController()); }
    catch (error) { failure(error); }
    finally { pushing = false; }
  }
  function signature(s: DeviceState) {
    return JSON.stringify([s.trackId, s.playing, !!s.along, s.with, s.startedAt == null, s.currentIndex, s.queueContext?.position, s.queueContext?.revision, s.queue.length, s.queue.slice(s.currentIndex, s.currentIndex + 200).join(), s.shuffle, s.repeat, Math.round(s.volume), s.sleepAt]);
  }
  let lastSignature = "", lastTime = 0, lastAt = 0;

  // One account, one queue: whenever this device's queue or current song changes, idle devices adopt it.
  // A device that is playing is never overwritten; it is the source of truth until it pauses.
  const syncIdentity = (s: DeviceState) => JSON.stringify([s.queueContext ?? s.queue, s.queueContext?.position ?? s.currentIndex, s.trackId, s.shuffle, s.repeat]);
  const startedAt = Date.now();
  let syncedIdentity = "", applying = false, syncBusy = false, syncTimer: ReturnType<typeof setTimeout> | null = null, lastReconcile = 0;
  async function pushQueue(onlyEmpty: boolean) {
    const self = device;
    if (stopped || suspended || !self || handoffBusy || syncBusy || applying || options.inJam?.()) return;
    const snapshot = state();
    if (!snapshot.queue.length || snapshot.along || snapshot.with) return;
    if (onlyEmpty && latest && Date.now() - latest.at < 12_000 &&
      !latest.rows.some((peer) => peer.id !== self.id && peer.online && !peer.state.playing && peer.state.queueLength === 0)) return;
    const total = snapshot.queueContext?.total ?? snapshot.queue.length;
    syncBusy = true;
    try {
      const peers = await request<ConnectableDevice[]>("");
      const targets = peers.filter((peer) => peer.id !== self.id && peer.online && !peer.state.playing &&
        (onlyEmpty ? peer.state.queueLength === 0 : !(peer.state.trackId === snapshot.trackId && peer.state.queueLength === total)));
      await Promise.all(targets.map((peer) => request(`/${self.id}/handoff`, { token: self.token, destinationId: peer.id, state: { ...snapshot, playing: false } }).catch(() => undefined)));
    } catch { /* the next change or reconcile retries */ }
    finally { syncBusy = false; }
  }
  function trackSync(current: DeviceState) {
    const identity = syncIdentity(current);
    if (identity === syncedIdentity) return;
    const quiet = applying || Date.now() - startedAt < 5000;
    syncedIdentity = identity;
    if (quiet) return;
    if (syncTimer) clearTimeout(syncTimer);
    syncTimer = setTimeout(() => void pushQueue(false), 1500);
  }
  const watcher = typeof setInterval === "function" && options.pollMs === undefined ? setInterval(() => {
    if (stopped || suspended || !device) return;
    let current: DeviceState;
    try { current = state(); } catch { return; }
    const expected = lastTime + (current.playing ? (Date.now() - lastAt) / 1000 : 0);
    if (signature(current) !== lastSignature || Math.abs(current.time - expected) > 1.5) void pushNow();
    if (options.syncQueue !== false) {
      trackSync(current);
      if (Date.now() - lastReconcile > 8000 && (typeof document === "undefined" || document.visibilityState === "visible")) {
        lastReconcile = Date.now();
        void pushQueue(true);
      }
    }
  }, 200) : null;

  const bridge: DeviceBridge = {
    get deviceId() { return device?.id ?? null; },
    dispose() {
      stopped = true;
      if (watcher) clearInterval(watcher);
      if (timer) clearTimeout(timer);
      if (syncTimer) clearTimeout(syncTimer);
      inFlight?.abort();
      executing?.abort();
      if (typeof window !== "undefined") {
        window.removeEventListener("pagehide", pageHide);
        window.removeEventListener("pageshow", pageShow);
      }
      if (activeBridge === bridge) activeBridge = null;
      latest = null;
      if (device) disconnect(device);
      device = null;
    },
    async handoffTo(destinationId: string) {
      if (!device || stopped) throw new Error("This browser is not connected yet. Try again shortly.");
      if (options.inJam?.()) throw new Error("Leave the Jam to move the music.");
      if (handoffBusy) throw new Error("A playback move is already in progress.");
      handoffBusy = true;
      const original = state();
      const identity = playbackIdentity(original);
      try {
        const admitted = await request<{ id: string; expiresAt: string }>(`/${device.id}/handoff`, {
          token: device.token, destinationId, state: original,
        });
        const deadline = Date.parse(admitted.expiresAt);
        while (!stopped && !suspended && Date.now() <= deadline) {
          const result = await request<{ status: string; error?: string | null }>(`/commands/${admitted.id}?wait=1`);
          if (stopped || suspended) throw new Error("This player disconnected during the move.");
          if (Date.now() > deadline) throw new Error("The other device did not answer. The music stays here.");
          if (result.status === "succeeded") {
            if (playbackIdentity(state()) !== identity) {
              throw new Error("The song changed during the move. Pause one of the devices.");
            }
            if (original.playing) await options.execute({ action: "pause" });
            // The timer moved along with the music.
            if (original.playing && original.sleepAt) await options.execute({ action: "sleep", value: 0 });
            return;
          }
          if (result.status === "failed" || result.status === "expired") {
            throw new Error(result.error || "The other device did not start. The music stays here.");
          }
        }
        throw new Error("The other device did not answer. The music stays here.");
      } finally { handoffBusy = false; }
    },
  };
  function pageHide() {
    suspended = true;
    if (timer) clearTimeout(timer);
    inFlight?.abort(); executing?.abort();
    if (device) disconnect(device);
    device = null;
  }
  function pageShow(event: PageTransitionEvent) {
    if (event.persisted && !stopped) { suspended = false; lastQueue = ""; void tick(); }
  }
  if (activeBridge) activeBridge.dispose();
  activeBridge = bridge;
  if (typeof window !== "undefined") {
    window.addEventListener("pagehide", pageHide);
    window.addEventListener("pageshow", pageShow);
  }
  void tick();
  return bridge;
}

export type ConnectableDevice = {
  id: string;
  name: string;
  online: boolean;
  lastSeenAt: string;
  state: { playing: boolean; queueLength: number; volume: number; trackId: string | null; along?: boolean | null };
};

async function deviceRequest<T>(path: string, value?: unknown): Promise<T> {
  const response = await fetch(`/api/devices${path}`, {
    method: value === undefined ? "GET" : "POST", cache: "no-store", credentials: "same-origin",
    ...(value === undefined ? {} : { headers: { "content-type": "application/json" }, body: JSON.stringify(value) }),
  });
  const result = await response.json().catch(() => ({}));
  if (!response.ok) throw new Error(typeof result.error === "string" ? result.error : "Device service did not respond.");
  return result as T;
}

async function waitForCommand(id: string) {
  const deadline = Date.now() + 20_000;
  while (Date.now() <= deadline) {
    // The server holds this request until the command settles, so no client-side polling delay.
    const result = await deviceRequest<{ status: string; error?: string | null }>(`/commands/${id}?wait=1`);
    if (result.status === "succeeded") return;
    if (result.status === "failed" || result.status === "expired") throw new Error(result.error || "The other device did not start playback.");
  }
  throw new Error("The other device did not answer. Check that Mint is open there.");
}

export async function listConnectableDevices() {
  const rows = await deviceRequest<ConnectableDevice[]>("");
  latest = { at: Date.now(), rows };
  return rows;
}

/** Make one signed-in device the output, pulling playback from whichever device currently has it. */
export async function connectToDevice(destinationId: string) {
  const localId = getLocalDeviceId();
  if (!localId) throw new Error("This browser is not connected yet. Try again shortly.");
  const devices = await listConnectableDevices();
  const destination = devices.find((device) => device.id === destinationId);
  if (!destination?.online) throw new Error("That device is asleep. Open Mint there and try again.");
  const source = playbackSource(devices, destinationId);
  if (!source) {
    if (!destination.state.queueLength) throw new Error("Play a song on one device before moving it.");
    return;
  }
  if (source.id === localId) {
    await handoffToDevice(destinationId);
    return;
  }
  const admitted = await deviceRequest<{ id: string; sourceId: string }>("/transfer", { destinationId });
  await waitForCommand(admitted.id);
  const paused = await deviceRequest<{ id: string }>("/complete-transfer", { commandId: admitted.id });
  await waitForCommand(paused.id);
}

const PREVIEW_INTERVAL_MS = 80;
let previewTimer: ReturnType<typeof setTimeout> | null = null;
let previewAt = 0;
let previewSeconds = 0;
/**
 * Tell every signed-in device where the playhead is while someone is dragging it. Ending the drag sends nothing: the
 * seek command moves the playback device, and its own report confirms the new position to everyone.
 */
export function previewDevicePosition(deviceId: string, seconds: number | null) {
  const local = deviceId === getLocalDeviceId();
  const send = (time: number) => {
    previewAt = Date.now();
    previewTimer = null;
    void deviceRequest(`/${deviceId}/position`, { time, scrubbing: true }).catch(() => undefined);
  };
  if (seconds === null) {
    if (local) scrubHold = { time: previewSeconds, until: Date.now() + 3000 };
    // The last position of a fast drag may still be waiting on the throttle; peers should hear it.
    if (previewTimer) { clearTimeout(previewTimer); send(previewSeconds); }
    return;
  }
  previewSeconds = seconds;
  if (local) scrubHold = { time: seconds, until: Date.now() + 10000 };
  const wait = PREVIEW_INTERVAL_MS - (Date.now() - previewAt);
  if (wait > 0) {
    if (!previewTimer) previewTimer = setTimeout(() => send(previewSeconds), wait);
    return;
  }
  send(seconds);
}

export async function controlDevice(deviceId: string, action: "play" | "pause" | "next" | "previous" | "seek" | "volume" | "shuffle" | "repeat" | "sleep" | "along", value?: number) {
  const admitted = await deviceRequest<{ id: string }>(`/${deviceId}/commands`, value === undefined ? { action } : { action, value });
  await waitForCommand(admitted.id);
}

export const readDeviceQueue = (deviceId: string) => deviceRequest<unknown>(`/${deviceId}/queue`);

export async function editDeviceQueue(deviceId: string, edit: DeviceQueueEdit) {
  const admitted = await deviceRequest<{ id: string }>(`/${deviceId}/commands`, { action: "queue-edit", edit });
  await waitForCommand(admitted.id);
}
