// The files the app keeps: downloads, covers, the DJ's lines. The page names them by address and can reach
// nothing outside this one folder.
import { createWriteStream, existsSync, mkdirSync, readFileSync, rmSync, statfsSync, statSync, writeFileSync } from "node:fs";
import { copyFile, mkdir, readdir, rename, rm, stat } from "node:fs/promises";
import { dirname, join } from "node:path";
import { Readable } from "node:stream";
import { pipeline } from "node:stream/promises";
import { HOST, inside, KEPT, SCHEME } from "./page.mjs";

export function createFiles(root, fetch) {
  for (const name of ["documents", "cache"]) mkdirSync(join(root, name), { recursive: true });
  const address = `${SCHEME}://${HOST}${KEPT}`;
  const jobs = new Map();
  function at(uri) {
    const file = typeof uri === "string" && uri.startsWith(address) && inside(root, uri.slice(address.length));
    if (!file || file === root) throw new Error("That file isn’t part of Mint.");
    return file;
  }
  async function size(path) {
    const info = await stat(path);
    if (!info.isDirectory()) return info.size;
    const sizes = await Promise.all((await readdir(path)).map(name => size(join(path, name)).catch(() => 0)));
    return sizes.reduce((sum, one) => sum + one, 0);
  }
  const free = () => { try { const disk = statfsSync(root); return disk.bavail * disk.bsize; } catch { return Number.MAX_SAFE_INTEGER; } };
  const now = {
    exists: uri => existsSync(at(uri)),
    size: uri => { try { return statSync(at(uri)).size; } catch { return 0; } },
    make: uri => { mkdirSync(at(uri), { recursive: true }); },
    write: (uri, bytes) => { const file = at(uri); mkdirSync(dirname(file), { recursive: true }); writeFileSync(file, bytes); },
    read: uri => readFileSync(at(uri)),
    remove: uri => { rmSync(at(uri), { recursive: true, force: true }); },
  };
  const later = {
    async info(uri) {
      const file = at(uri), info = await stat(file).catch(() => null);
      return info ? { exists: true, uri, isDirectory: info.isDirectory(), size: await size(file), modificationTime: info.mtimeMs / 1000 } : { exists: false, uri, isDirectory: false };
    },
    make: async uri => { await mkdir(at(uri), { recursive: true }); },
    move: async (from, to) => { const file = at(to); await rm(file, { recursive: true, force: true }); await rename(at(from), file); },
    remove: async uri => { await rm(at(uri), { recursive: true, force: true, maxRetries: 3 }); },
    async download(url, uri, headers = {}, job) {
      const file = at(uri), stop = new AbortController();
      if (job) jobs.set(job, stop);
      try {
        const response = await fetch(url, { headers, signal: stop.signal });
        await mkdir(dirname(file), { recursive: true });
        if (response.body) await pipeline(Readable.fromWeb(response.body), createWriteStream(file), { signal: stop.signal });
        const given = Object.fromEntries(response.headers), type = given["content-type"]?.split(";")[0].trim() ?? null;
        return { uri, status: response.status, headers: given, mimeType: type };
      } catch (error) {
        if (stop.signal.aborted) return undefined;
        throw error;
      } finally { jobs.delete(job); }
    },
    cancel: async job => { jobs.get(job)?.abort(); },
    free: async () => free(),
  };
  const run = (set, name, args) => { if (!Object.hasOwn(set, name)) throw new Error("Unknown file action."); return set[name](...args); };
  return { root, address, free, now: (name, ...args) => run(now, name, args), later: async (name, ...args) => run(later, name, args), copyOut: (uri, to) => copyFile(at(uri), to) };
}
