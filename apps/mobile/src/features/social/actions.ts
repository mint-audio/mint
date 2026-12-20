import type { Jam } from "./jam";

/** Runs actions one after another, so quick taps all arrive, in the order they were made. */
export function actionQueue(changed: (busy: boolean) => void) {
  let tail: Promise<unknown> = Promise.resolve(), waiting = 0, epoch = 0;
  return {
    /** Resolves to null when the action was dropped before its turn. */
    run<T>(action: () => Promise<T>): Promise<T | null> {
      const started = epoch;
      if (!waiting++) changed(true);
      const result = tail.then(() => started === epoch ? action() : null).finally(() => {
        if (started === epoch && !--waiting) changed(false);
      });
      tail = result.catch(() => {});
      return result;
    },
    /** Drops whatever hasn't finished and returns how many actions that was. */
    clear() {
      const dropped = waiting;
      epoch++;
      waiting = 0;
      tail = Promise.resolve();
      if (dropped) changed(false);
      return dropped;
    },
  };
}

/** What to send, worked out from the Jam as it is when its turn comes; null when there is nothing left to do. */
export type Body = object | ((jam: Jam) => object | null);

/** Keeps to the song that was tapped, wherever it is by then; a second tap moves it one further. */
export const moveBy = (entryId: number, by: number) => (jam: Jam) => {
  const from = jam.queue.findIndex(e => e.entryId === entryId), toIndex = from + by;
  return from < 0 || toIndex < 0 || toIndex >= jam.queue.length ? null : { op: "move", entryId, toIndex };
};

export const removal = (entryId: number) => (jam: Jam) =>
  jam.queue.some(e => e.entryId === entryId) ? { op: "remove", entryId } : null;
