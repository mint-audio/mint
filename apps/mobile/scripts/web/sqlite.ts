// The listener stores JSON records in one table, so this does exactly those statements: in memory and saved by the
// Windows app, or on localStorage in the browser preview, instead of shipping wa-sqlite and its isolation headers.
import { desktop } from "../../src/desktop/bridge";

const prefix = "mint.preview.records.";
const between = "\u0000";
const kept = new Map(desktop?.records.map(([scope, name, value]) => [scope + between + name, value]));
const store = desktop ? {
  get: (scope: string, name: string) => kept.get(scope + between + name) ?? null,
  set(scope: string, name: string, value: string) { kept.set(scope + between + name, value); desktop!.saveRecords([[scope, name, value]]); },
  drop(scope: string, name: string) { if (kept.delete(scope + between + name)) desktop!.saveRecords([[scope, name]]); },
  clear(scope: string) { for (const key of kept.keys()) if (key.startsWith(scope + between)) kept.delete(key); desktop!.saveRecords([[scope]]); },
} : {
  get: (scope: string, name: string) => localStorage.getItem(prefix + scope + between + name),
  set: (scope: string, name: string, value: string) => localStorage.setItem(prefix + scope + between + name, value),
  drop: (scope: string, name: string) => localStorage.removeItem(prefix + scope + between + name),
  clear: (scope: string) => Object.keys(localStorage).filter(key => key.startsWith(prefix + scope + between)).forEach(key => localStorage.removeItem(key)),
};

export function openDatabaseSync(_name: string) {
  return {
    execSync(_sql: string) {},
    getFirstSync<T>(sql: string, ...args: unknown[]): T | null {
      const health = /^SELECT value FROM records WHERE scope='health' AND name=\?/i.test(sql);
      if (!health && !/^SELECT value FROM records WHERE scope=\? AND name=\?/i.test(sql)) throw new Error(`Web SQL unsupported: ${sql}`);
      const value = health ? store.get("health", String(args[0])) : store.get(String(args[0]), String(args[1]));
      return value === null ? null : { value } as T;
    },
    runSync(sql: string, ...args: unknown[]) {
      const text = args.map(String);
      if (/^INSERT OR REPLACE INTO records VALUES\('health',\?,\?\)/i.test(sql)) store.set("health", text[0], text[1]);
      else if (/^INSERT OR REPLACE INTO records VALUES\(\?,\?,\?\)/i.test(sql)) store.set(text[0], text[1], text[2]);
      else if (/^DELETE FROM records WHERE scope=\? AND name=\?/i.test(sql)) store.drop(text[0], text[1]);
      else if (/^DELETE FROM records WHERE scope=\?$/i.test(sql)) store.clear(text[0]);
      else throw new Error(`Web SQL unsupported: ${sql}`);
      return { changes: 1, lastInsertRowId: 0 };
    },
  };
}
