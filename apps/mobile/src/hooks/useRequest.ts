import { useEffect, useMemo, useState } from "react";
import type { Client } from "../types";

/** What this page showed last time. It is there at once, while the newest is on its way. */
export const savedAnswer = <T,>(client: Client, path: string) => path ? client.read?.<T>(`get:${path}`) : undefined;

/** For setting state: the old answer stays if the new one is the same, so nothing is drawn again. */
export const keep = <T,>(next: T) => (old?: T) => JSON.stringify(old) === JSON.stringify(next) ? old! : next;

/** `data` stays while the same page loads again, and if that fails; `refreshing` is true meanwhile. */
export type Resource<T> = { data?: T; failed: boolean; refreshing?: boolean; retry(): void };

/** With `cancel`, leaving also stops the request, for lookups that are worthless once outdated. */
export function usePage<T>(client: Client, path: string, cancel = false): Resource<T> {
  const [attempt, retry] = useState(0);
  const [result, set] = useState<{ client: Client; path: string; attempt: number; data?: T; failed: boolean }>();
  useEffect(() => {
    if (!path) return;
    let active = true;
    const done = { client, path, attempt };
    const controller = new AbortController();
    client.request<T>(path, "GET", undefined, cancel ? controller.signal : undefined).then(
      data => { if (active) set({ ...done, data, failed: false }); },
      () => { if (active) set(last => ({ ...done, data: last?.client === client && last.path === path ? last.data : undefined, failed: true })); },
    );
    return () => { active = false; controller.abort(); };
  }, [client, path, attempt, cancel]);
  const mine = result?.client === client && result.path === path ? result : undefined;
  const settled = mine?.attempt === attempt;
  const saved = useMemo(() => savedAnswer<T>(client, path), [client, path]);
  const shown = mine ? mine.data : saved;
  return { data: shown, failed: settled && mine.failed, refreshing: !!mine?.data && !settled, retry: () => retry(x => x + 1) };
}
