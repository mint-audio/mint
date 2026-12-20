import * as z from "zod";

/** The songs a device is about to play, starting with its current one. `index` is that song's place in the whole queue. */
export const deviceQueueWindowSchema = z.object({
  index: z.number().int().nonnegative(), total: z.number().int().nonnegative(), trackIds: z.array(z.uuid()).max(1000),
});

/** Places count from the start of the whole queue; `trackId` guards against a queue that changed in the meantime. */
export type DeviceQueueEdit =
  | { action: "play" | "remove"; index: number; trackId: string }
  | { action: "move"; index: number; trackId: string; before: number }
  | { action: "append"; trackId: string; next?: boolean }
  | { action: "clear" };

/** Puts a song right after a later one. Edits only know "before", so that song then moves back in front of it. */
export function deviceQueueMoveAfter(row: { index: number; trackId: string }, target: { index: number; trackId: string }): DeviceQueueEdit[] {
  return [
    ...(target.index > row.index + 1 ? [{ action: "move" as const, ...row, before: target.index }] : []),
    { action: "move", ...target, before: target.index - 1 },
  ];
}

export interface DeviceQueueView<T> { index: number; total: number; items: { position: number; track: T }[] }

/** Finds the entry an edit names in the part of the queue a player holds, where `offset` is the place of its first song. */
export function deviceQueueEntry(trackIds: readonly string[], offset: number, index: number, trackId: string) {
  const at = index - offset;
  if (at < 0 || trackIds[at] !== trackId) throw new Error("The queue changed. Try again.");
  return at;
}

type Window = z.infer<typeof deviceQueueWindowSchema>;

/** What the queue looks like once the device has made the edit, so it can be shown before the device answers. */
export function applyDeviceQueueEdit(queue: Window, edit: DeviceQueueEdit): Window {
  const trackIds = queue.trackIds.slice();
  if (edit.action === "clear") return { ...queue, total: queue.index + 1, trackIds: trackIds.slice(0, 1) };
  if (edit.action === "append") return queue;
  const at = edit.index - queue.index;
  if (at < 0 || trackIds[at] !== edit.trackId) return queue;
  if (edit.action === "play") return { ...queue, index: edit.index, trackIds: trackIds.slice(at) };
  trackIds.splice(at, 1);
  if (edit.action !== "move") return { ...queue, total: queue.total - 1, trackIds };
  const before = edit.before - queue.index;
  trackIds.splice(before > at ? before - 1 : before, 0, edit.trackId);
  return { ...queue, trackIds };
}

/** Follows the queue of whichever device is playing, for every app that shows or edits it. */
export function createDeviceQueue<T extends { id: string }>({ read, songs, send }: {
  read: (deviceId: string) => Promise<unknown>;
  songs: (ids: string[]) => Promise<T[]>;
  send: (deviceId: string, edit: DeviceQueueEdit) => Promise<unknown>;
}) {
  const known = new Map<string, T>(), listeners = new Set<() => void>();
  let shown: { deviceId: string; queue: Window } | null = null;
  let version = 0, failed: string | null = null;
  let asked = 0, answered = 0, edited = 0, editing = 0, line: Promise<unknown> = Promise.resolve();
  const changed = () => { version++; listeners.forEach((listener) => listener()); };

  async function refresh(deviceId: string) {
    const turn = ++asked;
    // An answer from before an edit or a newer answer describes the past. One slower than the next question still counts.
    const stale = () => turn < answered || turn <= edited || editing > 0;
    try {
      const queue = deviceQueueWindowSchema.parse(await read(deviceId));
      if (stale()) return;
      if (known.size > 5000) known.clear();
      const missing = [...new Set(queue.trackIds)].filter((id) => !known.has(id));
      if (missing.length) {
        for (const track of await songs(missing)) known.set(track.id, track);
      }
      if (stale()) return;
      const same = !failed && shown?.deviceId === deviceId && !missing.length && JSON.stringify(shown.queue) === JSON.stringify(queue);
      answered = turn;
      shown = { deviceId, queue }; failed = null;
      if (!same) changed();
    } catch {
      if (!stale() && failed !== deviceId) { failed = deviceId; changed(); }
    }
  }

  return {
    refresh,
    /** Null until the queue around the playing song is known. */
    view(deviceId: string, trackId: string): DeviceQueueView<T> | null {
      if (shown?.deviceId !== deviceId) return null;
      const { index, total, trackIds } = shown.queue, at = trackIds.indexOf(trackId);
      if (at < 0) return null;
      return { index: index + at, total, items: trackIds.slice(at).flatMap((id, i) => {
        const track = known.get(id);
        return track ? [{ position: index + at + i, track }] : [];
      }) };
    },
    failed: (deviceId: string) => failed === deviceId,
    song: (id: string) => known.get(id),
    /** Shows the edit at once and sends edits one after another. Rejects, with the device's queue back, when it is refused. */
    async edit(deviceId: string, edit: DeviceQueueEdit) {
      editing++;
      if (shown?.deviceId === deviceId) { shown = { deviceId, queue: applyDeviceQueueEdit(shown.queue, edit) }; changed(); }
      const sent = line.then(() => send(deviceId, edit));
      line = sent.catch(() => undefined);
      try { await sent; }
      finally { editing--; edited = asked; if (!editing) void refresh(deviceId); }
    },
    subscribe: (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; },
    version: () => version,
  };
}
