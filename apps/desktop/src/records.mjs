// What the app remembers, as `scope, name, value`. The page holds all of it in memory, because it reads at any
// moment and can't wait; changes are written here as they happen.
import { DatabaseSync } from "node:sqlite";

export function createRecords(file) {
  const db = new DatabaseSync(file);
  db.exec("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; CREATE TABLE IF NOT EXISTS records(scope TEXT, name TEXT, value TEXT, PRIMARY KEY(scope,name));");
  // Answers to searches were kept once, and the page would load them all.
  db.exec("DELETE FROM records WHERE name GLOB 'get:*[?&]q=[^&]*'");
  const put = db.prepare("INSERT OR REPLACE INTO records VALUES(?,?,?)"), drop = db.prepare("DELETE FROM records WHERE scope=? AND name=?"), clear = db.prepare("DELETE FROM records WHERE scope=?");
  return {
    all: () => db.prepare("SELECT scope, name, value FROM records").all().map(({ scope, name, value }) => [scope, name, value]),
    /** `[scope, name, value]` each; without a value that record goes, without a name everything of the scope. */
    write(changes) {
      db.exec("BEGIN");
      try {
        for (const [scope, name, value] of changes) {
          if (name == null) clear.run(String(scope));
          else if (value == null) drop.run(String(scope), String(name));
          else put.run(String(scope), String(name), String(value));
        }
        db.exec("COMMIT");
      } catch (error) { db.exec("ROLLBACK"); throw error; }
    },
    close: () => db.close(),
  };
}
