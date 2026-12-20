// What this browser remembers of whoever hosts the music, for each member. While the DJ was a part of Mint all of it was
// in one place (`mint:djx:v1`): its memory goes to the plugin once, and the choices made then stay.
const OLD = "mint:djx:v1", START = "mint:host:";
export type HostStore = ReturnType<typeof hostStore>;

function get(key: string): unknown {
  try { return JSON.parse(localStorage.getItem(key) ?? "null") ?? undefined; } catch { return undefined; }
}
function set(key: string, value: unknown) { try { localStorage.setItem(key, JSON.stringify(value)); } catch { /* it works without */ } }
/** Once for the browser, not for each member: nobody knows whose memory it was but the one who is here first. */
const ONCE = "moved";

export function hostStore(feature: string, member: string) {
  const at = (key: string) => `${START}${feature}:${key === ONCE ? "" : `${member}:`}${key}`, listeners = new Set<() => void>();
  const old = () => feature === "dj" ? get(OLD) as { version?: unknown; persona?: unknown; commentary?: unknown } | undefined : undefined;
  return {
    read: <T,>(key: string) => (get(at(key)) ?? (key === "who" ? old()?.persona : undefined)) as T | undefined,
    write: (key: string, value: unknown) => set(at(key), value),
    before: () => { const memory = old(); return memory?.version === 1 ? memory : undefined; },
    commentary: (): "intro" | "quiet" => (get(at("commentary")) ?? old()?.commentary) === "quiet" ? "quiet" : "intro",
    talk(mode: "intro" | "quiet") { set(at("commentary"), mode); for (const listener of listeners) listener(); },
    subscribe: (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; },
  };
}
/** Mint starts from nothing, so whoever hosts does too. */
export function forgetHosts() { for (const key of Object.keys(localStorage)) if (key === OLD || key.startsWith("mint:djx") || key.startsWith(START)) localStorage.removeItem(key); }
