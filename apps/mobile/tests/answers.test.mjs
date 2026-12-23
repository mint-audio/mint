import assert from "node:assert/strict";
import { DatabaseSync } from "node:sqlite";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { answers, moveAnswers, sqliteStore } from "../src/services/answers.ts";

/** Real SQLite behind the calls that expo-sqlite has. */
function database(file = ":memory:") {
  const db = new DatabaseSync(file);
  return {
    execSync: sql => db.exec(sql),
    runSync: (sql, ...values) => db.prepare(sql).run(...values),
    getFirstSync: (sql, ...values) => db.prepare(sql).get(...values) ?? null,
    getAllSync: (sql, ...values) => db.prepare(sql).all(...values),
  };
}
const long = (n, of = "x") => of.repeat(n);

test("an answer comes back, to its own listener only, and says how old it is", () => {
  let time = 1000;
  const store = sqliteStore(database()), ada = answers(store, "ada", { now: () => time }), bob = answers(store, "bob", { now: () => time });
  ada.write("/a", { songs: [1] });
  assert.deepEqual(ada.read("/a"), { songs: [1] });
  assert.equal(bob.read("/a"), undefined);
  time += 500;
  assert.deepEqual(ada.fresh("/a", 501), { songs: [1] });
  assert.equal(ada.fresh("/a", 500), undefined);
  time = 0; // The clock was set back.
  assert.equal(ada.fresh("/a", 5000), undefined);
  ada.write("/a", undefined);
  assert.equal(ada.read("/a"), undefined);
});

test("what wasn't opened for longest makes room, and what downloads need stays", () => {
  let time = 0;
  const day = 86_400_000, store = sqliteStore(database());
  const kept = answers(store, "ada", { limit: 1000, needed: () => path => path === "/needed", now: () => time });
  kept.write("/needed", long(198));
  for (const path of ["/1", "/2", "/3"]) { time += day; kept.write(path, long(198)); }
  time += 2 * day;
  kept.read("/1");
  time += day;
  kept.write("/4", long(198));
  kept.write("/5", long(198));
  assert.deepEqual(store.list("ada").map(({ path }) => path), ["/needed", "/1", "/4", "/5"]);
  assert.ok(kept.size() <= 1000);
  kept.write("/huge", long(400));
  assert.equal(kept.read("/huge"), undefined);
  kept.clear();
  assert.deepEqual(store.list("ada").map(({ path }) => path), ["/needed"]);
});

test("a full or broken database never reaches the page", () => {
  const store = sqliteStore(database());
  let full = 1;
  const kept = answers({ ...store, put(...row) { if (full-- > 0) throw new Error("database or disk is full"); store.put(...row); } }, "ada");
  kept.write("/a", 1);
  assert.equal(kept.read("/a"), 1, "it makes room and tries again");
  full = Infinity;
  kept.write("/b", 1);
  assert.equal(kept.read("/b"), undefined);
  store.put("ada", "/half", '{"songs":[', 1);
  assert.equal(kept.read("/half"), undefined);
  assert.equal(store.get("ada", "/half"), undefined);
  const broken = () => { throw new Error("database disk image is malformed"); };
  const none = answers({ get: broken, put: broken, touch: broken, drop: broken, list: broken, clear: broken }, "ada");
  none.write("/a", 1); none.clear();
  assert.equal(none.read("/a"), undefined);
  assert.equal(none.size(), 0);
});

test("answers from before move out of the records once, lyrics first, and the records stay", t => {
  const folder = mkdtempSync(join(tmpdir(), "mint's-")), file = join(folder, "listener.db");
  t.after(() => rmSync(folder, { recursive: true }));
  const records = database(file), db = database(), store = sqliteStore(db);
  records.execSync("CREATE TABLE records(scope TEXT, name TEXT, value TEXT, PRIMARY KEY(scope,name))");
  const add = (name, value) => records.runSync("INSERT INTO records VALUES('ada',?,?)", name, value);
  add("likes", "[1]"); add("get:/api/player/lyrics/1", JSON.stringify(long(98)));
  add("get:/old", JSON.stringify(long(98))); add("get:/new", JSON.stringify(long(98)));
  moveAnswers(records, file, db, 250, 1e12);
  const kept = answers(store, "ada", { now: () => 1e12 });
  assert.equal(kept.read("/api/player/lyrics/1"), long(98));
  assert.equal(kept.read("/new"), long(98));
  assert.equal(kept.read("/old"), undefined);
  assert.equal(kept.fresh("/new", 1e9), undefined, "nobody knows how old it is");
  assert.deepEqual(records.getAllSync("SELECT name FROM records").map(({ name }) => name), ["likes"]);
  store.put("ada", "/new", "2", 5);
  moveAnswers(records, file, db, 250, 1e12);
  assert.equal(kept.read("/new"), 2);
});

test("a big pile from before moves in a moment", t => {
  const folder = mkdtempSync(join(tmpdir(), "mint-")), file = join(folder, "listener.db");
  t.after(() => rmSync(folder, { recursive: true }));
  const records = database(file), db = database(join(folder, "answers.db")), store = sqliteStore(db);
  records.execSync(`CREATE TABLE records(scope TEXT, name TEXT, value TEXT, PRIMARY KEY(scope,name));
    WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<3000) INSERT INTO records SELECT 'ada', 'get:/'||i, '"'||hex(randomblob(10000))||'"' FROM n`);
  const from = performance.now();
  moveAnswers(records, file, db);
  assert.ok(performance.now() - from < 2000);
  const all = store.list("ada");
  assert.ok(all.length > 450 && all.length <= 500);
  assert.equal(all.at(-1).path, "/3000");
});
