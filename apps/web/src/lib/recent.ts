/**
 * What pages showed last, so that going back shows them at once while the newest loads. Only in memory: a browser can
 * be shared, so nothing of a listener stays in it after Mint is closed.
 */
const LIMIT = 60;
const recent = new Map<string, unknown>();
let owner: string | undefined;
let turn = 0;

/** Called with who is signed in; somebody else starts with nothing. */
export function recentFor(id: string | undefined) {
  if (id === owner) return;
  owner = id;
  turn++;
  recent.clear();
}

/** Keeps the answer to a question asked now, unless something changed by the time it comes. */
export function rememberLater() {
  const asked = turn;
  return (key: string, value: unknown) => {
    if (asked !== turn || !owner) return;
    recent.delete(key);
    recent.set(key, value);
    if (recent.size > LIMIT) recent.delete(recent.keys().next().value!);
  };
}
export const recall = <T>(key: string) => recent.get(key) as T | undefined;

/** After a change here, what was shown before would be wrong. A like (`likes/…`) only changes lists that go by likes. */
export function forgetRecent(change = "") {
  turn++;
  if (!change.startsWith("likes/")) return recent.clear();
  for (const key of recent.keys()) if (!key.startsWith("collections") || (recent.get(key) as { rules?: unknown } | null)?.rules) recent.delete(key);
}
