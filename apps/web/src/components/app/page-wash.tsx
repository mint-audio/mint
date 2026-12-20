import { useEffect, useSyncExternalStore, type CSSProperties } from "react";
import { ArtworkLava } from "@/components/artwork";
import { useTheme } from "@/lib/theme";
import { pageWash, type WashColors } from "@mint/client/home";

/** What the open page shows: its cover, or the colours of generated art. */
let override: WashColors | string | null = null;
const listeners = new Set<() => void>();
const publish = (next: WashColors | string | null) => { override = next; listeners.forEach((listener) => listener()); };
const subscribe = (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; };

/** Colours the page from its own cover while it is open. */
export function usePageWash(...colors: [string, string, string]) {
  const [from, via, to] = colors;
  useEffect(() => { publish([from, via, to]); return () => publish(null); }, [from, via, to]);
}

/** Colours the page from the cover of what it shows while it is open. */
export function PageArt({ src }: { src?: string | null }) {
  useEffect(() => { if (!src) return; publish(src); return () => publish(null); }, [src]);
  return null;
}

const KEY = "mint.listening-art";
/** Remembers covers of what this listener has been playing, for pages opened while nothing plays. */
export function rememberListening(urls: string[]) {
  try { localStorage.setItem(KEY, JSON.stringify(urls.slice(0, 2))); } catch { /* Only decoration. */ }
}
function listening(): string[] {
  try { const value: unknown = JSON.parse(localStorage.getItem(KEY) ?? "[]"); return Array.isArray(value) ? value.filter((url) => typeof url === "string") : []; } catch { return []; }
}

/** The colour behind every page: soft, slow and always from music. A page that shows something uses its
    cover; otherwise it is what is playing, then what was played lately. It sits outside the scroller. */
export function PageWash({ page, playing, behind = false }: { page: string; playing?: string | null; /** Under a page that scrolls as a whole. */ behind?: boolean }) {
  const { theme } = useTheme();
  const own = useSyncExternalStore(subscribe, () => override, () => null);
  const recent = behind ? [] : listening();
  const art = typeof own === "string" ? own : own ? null : playing || recent[0];
  const [from, via, to] = Array.isArray(own) ? own : pageWash(page);
  const colors = { "--wash-from": from, "--wash-via": via, "--wash-to": to } as CSSProperties;
  if (theme.backdrop === "theme") return <div aria-hidden className={behind ? "theme-wash page-wash-behind" : "theme-wash"}><i /></div>;
  // Over artwork the page's colours are faint: just enough that a gray cover still has some.
  if (art) return <div aria-hidden className="page-wash page-wash-art" style={colors}><ArtworkLava src={art} under={own ? art : recent.find((url) => url !== art) ?? art} /></div>;
  return <div aria-hidden className={behind ? "page-wash page-wash-behind" : "page-wash"} style={colors}><i /></div>;
}
