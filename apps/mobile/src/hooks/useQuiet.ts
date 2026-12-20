import { useRef } from "react";

/**
 * Keeps handing back the same object until something in it really changes, so what reads it only draws then.
 * Functions keep one identity and always call the newest version. With `watch`, only those names and functions that
 * come or go count as a change; everything else reads its newest value whenever asked. A field added later is
 * therefore quiet by itself, which matters for the player: its position changes twice a second.
 */
export function useQuiet<T extends object>(value: T, watch?: readonly (keyof T)[]): T {
  const latest = useRef(value);
  latest.current = value;
  const calls = useRef(new Map<string, unknown>()).current;
  const kept = useRef<{ shown: object; watched: Map<string, unknown> }>(undefined);
  const watched = new Map<string, unknown>(), live: string[] = [];
  for (const [name, item] of Object.entries(value)) {
    if (typeof item === "function") {
      if (!calls.has(name)) calls.set(name, (...input: unknown[]) => (latest.current as Record<string, (...input: unknown[]) => unknown>)[name]?.(...input));
      watched.set(name, calls.get(name));
    } else if (!watch || watch.includes(name as keyof T)) watched.set(name, item);
    else live.push(name);
  }
  const old = kept.current?.watched;
  if (!old || old.size !== watched.size || [...watched].some(([name, item]) => !old.has(name) || !Object.is(old.get(name), item))) {
    kept.current = { shown: Object.fromEntries(watched), watched };
  }
  // Also for one that wasn't there before, such as a sleep timer.
  const { shown } = kept.current!;
  for (const name of live) if (!(name in shown)) Object.defineProperty(shown, name, { enumerable: true, get: () => latest.current[name as keyof T] });
  return shown as T;
}
