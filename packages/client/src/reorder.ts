/** Dragging a song to a new place, the same way in the browser and on the phone. */

/** Where a moved song lands: right before another one, or right after it when it becomes the last. */
export type Landing = { neighbor: string; after: boolean };

export function moved<T>(items: readonly T[], from: number, to: number): T[] {
  const next = items.slice();
  next.splice(to, 0, ...next.splice(from, 1));
  return next;
}

/** Names the new place by its neighbour, so it still holds if the list changed elsewhere. Null when nothing moves. */
export function landing(keys: readonly string[], from: number, to: number): Landing | null {
  const key = keys[from];
  if (key === undefined || from === to || keys[to] === undefined) return null;
  const next = moved(keys, from, to);
  return to === next.length - 1 ? { neighbor: next[to - 1]!, after: true } : { neighbor: next[to + 1]!, after: false };
}

/** A key per row that follows a song when it moves, also when the song is listed twice. */
export function songKeys(ids: readonly string[]): string[] {
  const seen = new Map<string, number>();
  return ids.map((id) => {
    const nth = (seen.get(id) ?? 0) + 1;
    seen.set(id, nth);
    return `${id}:${nth}`;
  });
}

/** The order to draw while a move is being saved: the dropped one, for as long as it lists the same songs. */
export function heldOrder(keys: readonly string[], held: readonly string[] | null): readonly string[] {
  if (!held || held.length !== keys.length) return keys;
  const known = new Set(keys);
  return held.every((key) => known.has(key)) ? held : keys;
}

/** All keys after a move, for lists that are saved whole. */
export const landed = (keys: readonly string[], key: string, { neighbor, after }: Landing): string[] => {
  const rest = keys.filter((other) => other !== key);
  rest.splice(rest.indexOf(neighbor) + (after ? 1 : 0), 0, key);
  return rest;
};
