import { readFileSync, renameSync, writeFileSync } from "node:fs";

const DEFAULTS = { tray: true, startup: false, discord: false, bounds: null, maximized: false };

export function createSettings(file) {
  const read = path => { try { return JSON.parse(readFileSync(path, "utf8")); } catch { return {}; } };
  // Written beside it first, so that a power cut leaves the old one.
  const write = (path, value) => { writeFileSync(`${path}.new`, JSON.stringify(value)); renameSync(`${path}.new`, path); };
  const secret = file.replace(/\.json$/, "-secret.json");
  let kept = { ...DEFAULTS, ...read(file) };
  return {
    all: () => kept,
    change(next) {
      kept = { ...kept, ...Object.fromEntries(Object.entries(next).filter(([name]) => name in DEFAULTS)) };
      try { write(file, kept); } catch { /* A full disk: it holds until Mint closes. */ }
    },
    secrets: () => read(secret),
    keepSecrets: value => write(secret, value),
  };
}
