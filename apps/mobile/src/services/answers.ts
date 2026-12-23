// What Mint answered last, so a page is there at once and works without a connection. It can always be asked for
// again, so it has a limit, and trouble with it never reaches a page. What can't be lost (the queue, likes and plays
// on their way, downloads) is in the records of client.ts.

export type Kept = { value: string; /** When Mint said so. */ at: number; /** When it was last shown, to the day. */ used: number };
export type Store = {
  get(scope: string, path: string): Kept | undefined;
  put(scope: string, path: string, value: string, now: number): void;
  touch(scope: string, path: string, now: number): void;
  drop(scope: string, paths: string[]): void;
  /** Everything of a scope, longest unused first. */
  list(scope: string): { path: string; bytes: number }[];
  clear(scope: string): void;
};

/** The part of expo-sqlite this needs. */
export type Database = {
  execSync(sql: string): void;
  runSync(sql: string, ...values: (string | number)[]): unknown;
  getFirstSync<T>(sql: string, ...values: (string | number)[]): T | null;
  getAllSync<T>(sql: string, ...values: (string | number)[]): T[];
};

const DAY = 86_400_000;
/** On this device, in characters. */
export const ANSWERS_LIMIT = 40e6;

function together(db: Database, work: () => void) {
  db.execSync("BEGIN");
  try { work(); db.execSync("COMMIT"); }
  catch (error) { try { db.execSync("ROLLBACK"); } catch { /* SQLite already did. */ } throw error; }
}

export function sqliteStore(db: Database): Store {
  // The value comes last, so that listing never reads it.
  db.execSync(`PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
    CREATE TABLE IF NOT EXISTS answers(scope TEXT, path TEXT, at INTEGER, used INTEGER, bytes INTEGER, value TEXT, PRIMARY KEY(scope,path));`);
  return {
    get: (scope, path) => db.getFirstSync<Kept>("SELECT value, at, used FROM answers WHERE scope=? AND path=?", scope, path) ?? undefined,
    put: (scope, path, value, now) => { db.runSync("INSERT OR REPLACE INTO answers(scope,path,value,at,used,bytes) VALUES(?,?,?,?,?,?)", scope, path, value, now, now, value.length); },
    touch: (scope, path, now) => { db.runSync("UPDATE answers SET used=? WHERE scope=? AND path=?", now, scope, path); },
    drop: (scope, paths) => together(db, () => { for (const path of paths) db.runSync("DELETE FROM answers WHERE scope=? AND path=?", scope, path); }),
    list: scope => db.getAllSync("SELECT path, bytes FROM answers WHERE scope=? ORDER BY used, rowid", scope),
    clear: scope => { db.runSync("DELETE FROM answers WHERE scope=?", scope); },
  };
}

/**
 * Up to 3.16 answers were among the records, without a limit. Lyrics and levels, which downloads need, move first, then
 * the newest. The app waits for this when it opens, so SQLite does it alone and most of a big pile stays behind.
 */
export function moveAnswers(records: Database, file: string, db: Database, limit = 10e6, now = Date.now()) {
  if (!records.getFirstSync("SELECT 1 FROM records WHERE name GLOB 'get:*' LIMIT 1")) return;
  db.execSync(`ATTACH DATABASE '${file.replaceAll("'", "''")}' AS old`);
  try {
    db.runSync(`INSERT OR IGNORE INTO answers(scope,path,value,at,used,bytes)
      SELECT r.scope, substr(r.name,5), r.value, 0, ?-o.place, o.bytes FROM (
        SELECT id, bytes, row_number() OVER newest AS place, sum(bytes) OVER newest AS total FROM (
          SELECT rowid AS id, length(value) AS bytes, name GLOB 'get:/api/player/lyrics/*' OR name GLOB 'get:/api/player/analysis/*' AS first
          FROM old.records WHERE name GLOB 'get:*')
        WINDOW newest AS (ORDER BY first DESC, id DESC)) o
      JOIN old.records r ON r.rowid=o.id WHERE o.total<=?`, now, limit);
  } finally { db.execSync("DETACH DATABASE old"); }
  records.runSync("DELETE FROM records WHERE name GLOB 'get:*'");
}

/** `needed` gives a test for what stays whatever the limit: what downloads show without a connection. */
export function answers(store: Store, scope: string, { limit = ANSWERS_LIMIT, needed = () => () => false, now = Date.now }: {
  limit?: number; needed?(): (path: string) => boolean; now?(): number;
} = {}) {
  /** Counted when it first matters, and then a little too high, because what is replaced still counts. */
  let size: number | undefined;
  const quietly = <T,>(work: () => T): T | undefined => { try { return work(); } catch { return undefined; } };
  function trim(most: number) {
    const all = store.list(scope), stays = needed(), gone: string[] = [];
    let left = all.reduce((sum, { bytes }) => sum + bytes, 0);
    if (left > most) for (const { path, bytes } of all) {
      if (left <= most * 0.8) break;
      if (stays(path)) continue;
      gone.push(path);
      left -= bytes;
    }
    if (gone.length) store.drop(scope, gone);
    // If what is needed fills it alone, it isn't counted again for every answer.
    size = left > most ? most * 0.8 : left;
  }
  function kept(path: string) {
    const row = quietly(() => store.get(scope, path));
    if (row && now() - row.used > DAY) quietly(() => store.touch(scope, path, now()));
    return row;
  }
  function parsed<T>(path: string, row: Kept | undefined): T | undefined {
    if (!row) return;
    try { return JSON.parse(row.value) as T; } catch { quietly(() => store.drop(scope, [path])); }
  }
  return {
    read: <T,>(path: string) => parsed<T>(path, kept(path)),
    /** Only if Mint said so less than `ms` ago. */
    fresh<T>(path: string, ms: number) {
      const row = kept(path), age = row ? now() - row.at : Infinity;
      return age >= 0 && age < ms ? parsed<T>(path, row) : undefined;
    },
    write(path: string, data: unknown) {
      if (data === undefined) return void quietly(() => store.drop(scope, [path]));
      const value = JSON.stringify(data);
      // One that would push out everything else isn't worth it.
      if (value.length > limit / 4) return void quietly(() => store.drop(scope, [path]));
      const put = () => store.put(scope, path, value, now());
      try { put(); }
      catch { quietly(() => { trim(limit / 4); put(); }); } // A full device: less of it is better than none.
      quietly(() => { if (size === undefined || (size += value.length) > limit) trim(limit); });
    },
    size: () => quietly(() => store.list(scope).reduce((sum, { bytes }) => sum + bytes, 0)) ?? 0,
    /** Lets go of everything that isn't needed. */
    clear() { quietly(() => { const stays = needed(); store.drop(scope, store.list(scope).flatMap(({ path }) => stays(path) ? [] : [path])); }); size = undefined; },
  };
}
