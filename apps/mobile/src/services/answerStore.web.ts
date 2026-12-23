// The Windows app reads what it kept when it opens, so this one is in memory and saves along
// (apps/desktop/src/records.mjs). The browser preview has it only in memory.
import { desktop } from "../desktop/bridge";
import type { Kept, Store } from "./answers";

/** Its rows are among the records there, as `<when>|<answer>`. */
const PLACE = "answers:";

export function openAnswers(_records: unknown): Store {
  const scopes = new Map<string, Map<string, Kept>>();
  const of = (scope: string) => { let rows = scopes.get(scope); if (!rows) scopes.set(scope, rows = new Map()); return rows; };
  const save = (scope: string, path: string, { at, value }: Kept) => desktop?.saveRecords([[PLACE + scope, path, `${at}|${value}`]]);
  for (const [scope, path, text] of desktop?.records ?? []) if (scope.startsWith(PLACE)) {
    const end = text.indexOf("|"), at = Number(text.slice(0, end)) || 0;
    of(scope.slice(PLACE.length)).set(path, { value: text.slice(end + 1), at, used: at });
  }
  return {
    get: (scope, path) => of(scope).get(path),
    put(scope, path, value, now) { const row = { value, at: now, used: now }; of(scope).set(path, row); save(scope, path, row); },
    touch(scope, path, now) { const row = of(scope).get(path); if (row) row.used = now; },
    drop(scope, paths) { for (const path of paths) of(scope).delete(path); if (paths.length) desktop?.saveRecords(paths.map(path => [PLACE + scope, path])); },
    list: scope => [...of(scope)].sort(([, a], [, b]) => a.used - b.used).map(([path, { value }]) => ({ path, bytes: value.length })),
    clear(scope) { scopes.delete(scope); desktop?.saveRecords([[PLACE + scope]]); },
  };
}
