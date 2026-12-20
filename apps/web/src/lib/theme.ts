import { useSyncExternalStore } from "react";
import { wearGamePack } from "./game-pack";
import { PIXEL_ICONS, pixelPath } from "@mint/client/pixels";
import { FONTS, THEMES, edgeShadow, isLight, mintTheme, readTheme, tile, withoutCode, type FontId, type Theme } from "@mint/client/theme";

/** What this browser wears. `id` is a theme that comes with Mint, a saved one, or "server" for what this server opens with. */
export type Worn = { id: string; theme: Theme };
const KEY = "mint:theme", SERVER = "mint:theme:server";
const listeners = new Set<() => void>();
const saved = (key: string) => { try { return JSON.parse(globalThis.localStorage?.getItem(key) ?? "null") as unknown; } catch { return null; } };
const keep = (key: string, value: unknown) => { try { if (value) localStorage.setItem(key, JSON.stringify(value)); else localStorage.removeItem(key); } catch { /* it just won't persist */ } };

function load(): Worn {
  const own = saved(KEY) as Partial<Worn> | null, theme = readTheme(own?.theme);
  // A theme that comes with Mint is always the newest version of itself.
  const builtin = THEMES.find(({ id }) => id === own?.id)?.theme;
  return (builtin ?? theme) && typeof own?.id === "string" ? { id: own.id, theme: builtin ?? theme! } : { id: "server", theme: readTheme(saved(SERVER)) ?? mintTheme };
}
let worn = load();

/** Every custom property a theme sets; the rest of Mint's styles follow from them. */
export function themeVars(theme: Theme): Record<string, string> {
  const { colors: c, roundness } = theme, light = isLight(theme);
  const family = (id: FontId) => { const web = FONTS.find((font) => font.id === id)?.web; return `${web ? `"${web}", ` : "var(--font-figtree), "}ui-sans-serif, system-ui, sans-serif`; };
  const texture = tile(theme);
  const corner = (rem: number) => `${Math.round(rem * roundness * 1000) / 1000}rem`;
  const radii = { xs: 0.125, sm: 0.25, md: 0.375, lg: 0.5, xl: 0.75, "2xl": 1, "3xl": 1.5, "4xl": 2, control: 0.75, surface: 1 };
  return {
    "--color-bg": c.bg, "--color-surface": c.surface, "--color-elevated": c.elevated, "--color-hover": c.hover, "--color-line": c.line,
    "--color-fg": c.text, "--color-muted": c.muted, "--color-faint": c.muted, "--color-mint": c.accent, "--color-mint-strong": `color-mix(in oklab, ${c.accent} 80%, ${light ? "#000" : "#fff"})`,
    "--color-mint-ink": c.ink, "--color-danger": c.danger,
    // Notes, info and good news come from the theme's own colours on light themes; the stylesheet's pale ones only read on dark.
    "--color-warn": light ? `color-mix(in oklab, ${c.danger} 62%, ${c.text})` : "", "--color-info": light ? `color-mix(in oklab, ${c.accent} 70%, ${c.text})` : "",
    "--color-success": light ? `color-mix(in oklab, ${c.accent} 55%, ${c.text})` : "",
    "--font-sans": family(theme.font), "--font-heading": theme.heading === "usual" ? family(theme.font) : family(theme.heading),
    ...Object.fromEntries(Object.entries(radii).map(([name, rem]) => [`--radius-${name}`, corner(rem)])),
    // Pills and circles stay whole until a theme is clearly meant to be square.
    "--radius-pill": roundness >= 0.8 ? "9999px" : corner(1.2), "--spacing": `${0.25 * theme.spacing}rem`,
    "--gradient-action": `linear-gradient(${c.accent}, ${c.accent})`, "--gradient-atmosphere": `linear-gradient(120deg, ${c.elevated}, ${c.bg} 90%)`,
    "--theme-edge": edgeShadow(theme) ?? "none", "--icon-weight": String(theme.iconWeight), "--wash-scrim": light ? c.surface : "#0c0e10",
    "--theme-texture": texture ? `url("data:image/svg+xml,${encodeURIComponent(`<svg xmlns='http://www.w3.org/2000/svg' width='${texture.size}' height='${texture.size}' shape-rendering='${theme.texture === "blocks" ? "crispEdges" : "auto"}'>${texture.body.replaceAll('"', "'")}</svg>`)}")` : "none",
    "--theme-glow": [0, 1, 2].map((at) => theme.glow[at]).map((color, at) => color && `radial-gradient(60% 55% at ${["12% 8%", "85% 35%", "40% 100%"][at]}, color-mix(in srgb, ${color} 70%, transparent), transparent)`).filter(Boolean).join(", ") || "none",
  };
}

const MINT_VARS = Object.keys(themeVars(mintTheme));
function paint(theme: Theme) {
  if (typeof document === "undefined") return;
  const { style, dataset } = document.documentElement;
  const plain = JSON.stringify(theme) === JSON.stringify(mintTheme);
  // Mint's own look is the stylesheet itself.
  const vars = plain ? {} : themeVars(theme);
  for (const name of MINT_VARS) if (vars[name]) style.setProperty(name, vars[name]); else style.removeProperty(name);
  style.fontSize = theme.textSize === 1 ? "" : `${theme.textSize * 100}%`;
  const mark = (name: string, value: string | false) => { if (value) dataset[name] = value; else delete dataset[name]; };
  mark("themed", !plain && "yes");
  mark("light", isLight(theme) && "yes");
  mark("edge", theme.edge !== "soft" && theme.edge);
  mark("texture", theme.texture !== "none" && theme.texture);
  mark("backdrop", theme.backdrop === "theme" && "theme");
  mark("sharp", theme.sharpIcons && "yes");
  mark("look", theme.look !== "plain" && theme.look);
  const { nav, player, frame, cards, covers, features, pixelIcons } = theme.layout;
  if (theme.look === "blocks") void wearGamePack();
  mark("layout", !plain && "yes");
  mark("nav", nav); mark("player", player); mark("frame", frame !== "none" && frame); mark("cards", cards !== "cover" && cards);
  mark("covers", covers !== "usual" && covers); mark("features", features !== "color" && features); mark("icons", pixelIcons && "pixel");
  mark("square", theme.roundness < 0.8 && "yes");
  if (pixelIcons && !document.getElementById("pixel-icons")) { const icons = document.createElement("style"); icons.id = "pixel-icons"; icons.textContent = pixelIconCss(); document.head.append(icons); }
  let sheet = document.getElementById("theme-css");
  if (theme.css && !sheet) { sheet = document.createElement("style"); sheet.id = "theme-css"; document.head.append(sheet); }
  if (sheet) sheet.textContent = theme.css;
  document.querySelector('meta[name="theme-color"]')?.setAttribute("content", theme.colors.bg);
  const icon = document.querySelector('link[rel="icon"]');
  icon?.setAttribute("href", theme.app.mark ? `data:image/svg+xml,${encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><text x="16" y="25" font-size="25" text-anchor="middle">${theme.app.mark.replace(/[<&]/g, "")}</text></svg>`)}` : "/assets/icon.svg");
}

/** Every line icon that has a pixel twin, drawn by the stylesheet so no screen has to know. */
function pixelIconCss() {
  return Object.keys(PIXEL_ICONS).map((name) => `html[data-icons="pixel"] svg.lucide-${name}{--pixels:url("data:image/svg+xml,${encodeURIComponent(`<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 12 12' shape-rendering='crispEdges'><path d='${pixelPath(name)}'/></svg>`)}");background:currentColor;mask:var(--pixels) center/contain no-repeat}html[data-icons="pixel"] svg.lucide-${name}>*{display:none}`).join("");
}

const publish = (next: Worn) => { worn = next; paint(worn.theme); listeners.forEach((listener) => listener()); };

/** Keeps a theme on this device. Only your own themes bring their CSS along. */
export function wear(id: string, theme: Theme, own = false) {
  const next = { id, theme: own ? theme : withoutCode(theme) };
  keep(KEY, next);
  publish(next);
}
/** Shows a theme that is still being made, without keeping it. */
export const tryOn = (theme: Theme) => paint(theme);
/** Back to what this device keeps. */
export const putBack = () => paint(worn.theme);
/** Back to what this server opens with. */
export function wearServer() { keep(KEY, null); publish(load()); }

/** Asked once per visit. Someone who picked a theme keeps it. */
export async function loadServerTheme(fetcher: typeof fetch = fetch) {
  const response = await fetcher("/api/themes/server", { signal: AbortSignal.timeout(15_000) }).catch(() => null);
  if (!response?.ok) return;
  const body = await response.json().catch(() => null) as { theme?: unknown } | null;
  const theme = readTheme(body?.theme);
  if (JSON.stringify(theme) === JSON.stringify(readTheme(saved(SERVER)))) return;
  keep(SERVER, theme);
  if (worn.id === "server") publish(load());
}

const subscribe = (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; };
export const wornTheme = () => worn.theme;
export const useTheme = () => useSyncExternalStore(subscribe, () => worn, () => worn);

paint(worn.theme);
