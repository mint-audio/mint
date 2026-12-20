import { DEVICE_ONLINE_MS } from "@mint/client/devices";
import { deviceQueueMoveAfter, type DeviceQueueEdit, type DeviceQueueView } from "@mint/client/device-queue";
import type { PlayerCommand, PlayerItem } from "./player-protocol";

export interface AccountDeviceSnapshot {
  id: string;
  name: string;
  online: boolean;
  lastSeenAt: string;
  state: {
    /** It plays the same as another device ("Play here too"), so it is never the one to show. */
    along?: boolean;
    startedAt?: number | null;
    nextId?: string | null;
    playing: boolean;
    trackId: string | null;
    time: number;
    duration: number;
    volume: number;
    shuffle: boolean;
    repeat: 0 | 1 | 2;
    sleepAt?: number | null;
  };
}

/** Seconds to draw. `now` is on the server's clock, the same clock as `reportedAt`. A scrub holds the dragged position. */
export function shownPlaybackSeconds(report: { time: number; duration: number; playing: boolean; scrubbing: boolean; reportedAt: number }, now: number) {
  const time = report.scrubbing || !report.playing ? report.time : report.time + Math.max(0, now - report.reportedAt) / 1000;
  return report.duration > 0 ? Math.min(report.duration, time) : time;
}

/** The other device this tab should display. A song playing here stays here. Otherwise follow a device that is actually playing, and keep that device after it pauses. Heartbeats from other paused devices do not take the player. */
export function chooseAccountPlayback<T extends { id: string; online: boolean; lastSeenAt: string; state: { playing: boolean; trackId: string | null; along?: boolean } }>(
  devices: T[], localId: string | null, localPlaying: boolean, stickTo: string | null = null,
) {
  if (localPlaying) return null;
  const others = devices.filter((device) => device.online && device.id !== localId && device.state.trackId && !device.state.along);
  const playing = others.filter((device) => device.state.playing);
  if (playing.length) {
    return playing.find((device) => device.id === stickTo) ?? [...playing].sort((a, b) => b.lastSeenAt.localeCompare(a.lastSeenAt))[0] ?? null;
  }
  return others.find((device) => device.id === stickTo) ?? null;
}

const isSong = (item: PlayerItem) => item.type === "track" && /^[\da-f]{8}(-[\da-f]{4}){3}-[\da-f]{12}$/i.test(item.id);

/** A command that changes which songs come next, rather than the song that is playing. */
export function isQueueCommand(command: PlayerCommand) {
  return ["clear", "skip", "remove", "move", "add-to-queue", "next-in-queue"].includes(command.action) || "item" in command && !!command.item.queueId;
}

/** The same change as an edit for another device, whose rows use their place in its queue as `queueId`. Null when it cannot be sent. */
export function deviceQueueEdit(command: PlayerCommand, queue: DeviceQueueView<PlayerItem> | null): DeviceQueueEdit | null {
  const at = (queueId?: string) => {
    const row = queue?.items.find((item) => String(item.position) === queueId);
    return row && { index: row.position, trackId: row.track.id };
  };
  switch (command.action) {
    case "clear": return { action: "clear" };
    case "add-to-queue": case "next-in-queue":
      return isSong(command.item) ? { action: "append", trackId: command.item.id, next: command.action === "next-in-queue" } : null;
    case "play": case "skip": {
      const row = at("item" in command ? command.item.queueId : command.queueId);
      return row ? { action: "play", ...row } : null;
    }
    case "remove": { const row = at(command.queueId); return row ? { action: "remove", ...row } : null; }
    case "move": { const row = at(command.queueId), before = at(command.before); return row && before ? { action: "move", ...row, before: before.index } : null; }
    default: return null;
  }
}

/** Every edit a command takes: moving a song to the very end needs two. */
export function deviceQueueEdits(command: PlayerCommand, queue: DeviceQueueView<PlayerItem> | null): DeviceQueueEdit[] {
  const edit = deviceQueueEdit(command, queue);
  if (command.action !== "move" || !command.after || edit?.action !== "move") return edit ? [edit] : [];
  const target = queue!.items.find((item) => item.position === edit.before)!;
  return edit.index < target.position ? deviceQueueMoveAfter({ index: edit.index, trackId: edit.trackId }, { index: target.position, trackId: target.track.id }) : [];
}

export function deviceIsOnline(reportedAt: number, now = Date.now()) {
  return now - reportedAt <= DEVICE_ONLINE_MS;
}
