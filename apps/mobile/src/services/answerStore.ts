import * as SQLite from "expo-sqlite";
import { moveAnswers, sqliteStore, type Store } from "./answers";

const FILE = "answers.db";

/** In a file of its own: if it breaks, a new one takes its place and nobody loses a download. */
export function openAnswers(records: SQLite.SQLiteDatabase): Store {
  let db: SQLite.SQLiteDatabase | undefined;
  const open = (name: string) => { db = SQLite.openDatabaseSync(name); return sqliteStore(db); };
  let store: Store;
  try { store = open(FILE); }
  catch {
    try { db?.closeSync(); SQLite.deleteDatabaseSync(FILE); store = open(FILE); }
    catch { store = open(":memory:"); }
  }
  try { moveAnswers(records, records.databasePath, db!); } catch { /* Tried again on the next start. */ }
  return store;
}
