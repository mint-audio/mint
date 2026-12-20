import * as z from "zod";

/**
 * A theme is plain data: colours, type, shape, texture and the name of the app. The web, the phone and the
 * desktop app all read this one format, so a theme made in one place looks the same everywhere.
 */
const hex = z.string().regex(/^#[0-9a-fA-F]{6}$/).transform((value) => value.toLowerCase());
const between = (low: number, high: number, usual: number) => z.number().min(low).max(high).catch(usual);

export const COLORS = [
  { key: "bg", title: "Background" }, { key: "surface", title: "Pages" }, { key: "elevated", title: "Cards" },
  { key: "hover", title: "Pressed and hovered" }, { key: "line", title: "Lines" }, { key: "text", title: "Text" },
  { key: "muted", title: "Quiet text" }, { key: "accent", title: "Buttons and highlights" }, { key: "ink", title: "Text on buttons" },
  { key: "danger", title: "Warnings" },
] as const;
export type ThemeColor = (typeof COLORS)[number]["key"];

export const FONTS = [
  { id: "usual", title: "Usual", web: "", single: false },
  { id: "pixel", title: "Pixel", web: "Pixelify Sans", single: false },
  { id: "block", title: "Blocky", web: "Monocraft", single: false },
  { id: "terminal", title: "Terminal", web: "VT323", single: true },
  { id: "mono", title: "Typewriter", web: "JetBrains Mono", single: false },
  { id: "serif", title: "Book", web: "Lora", single: false },
  { id: "round", title: "Round", web: "Nunito", single: false },
  { id: "wide", title: "Space", web: "Orbitron", single: false },
  { id: "hand", title: "Handwritten", web: "Patrick Hand", single: true },
] as const;
export type FontId = (typeof FONTS)[number]["id"];
const fontIds = FONTS.map(({ id }) => id) as [FontId, ...FontId[]];

export const EDGES = [
  { id: "soft", title: "None" }, { id: "line", title: "Outline" }, { id: "bevel", title: "3D" }, { id: "glow", title: "Glow" },
] as const;
export const TEXTURES = [
  { id: "none", title: "None" }, { id: "blocks", title: "Blocks" }, { id: "grid", title: "Grid" }, { id: "scanlines", title: "Screen lines" },
  { id: "dots", title: "Dots" }, { id: "paper", title: "Paper" }, { id: "wood", title: "Wood" }, { id: "checker", title: "Checkers" }, { id: "stars", title: "Stars" },
] as const;
/** Art and details drawn for one theme. A theme made from it keeps them. */
export const LOOKS = [
  { id: "plain", title: "None" }, { id: "blocks", title: "Blocks" }, { id: "desktop95", title: "Desktop 95" }, { id: "terminal", title: "Terminal" },
  { id: "pocket", title: "Pocket" }, { id: "hifi", title: "Hi-Fi" }, { id: "arcade", title: "Arcade" }, { id: "press", title: "The Press" },
] as const;
/** Where things are. Narrow windows and phones keep the player and the places at the bottom. */
export const NAVS = [{ id: "side", title: "Left" }, { id: "right", title: "Right" }, { id: "top", title: "Top" }, { id: "dock", title: "Bottom" }] as const;
export const PLAYERS = [{ id: "bar", title: "Bottom" }, { id: "top", title: "Top" }, { id: "float", title: "Floating" }, { id: "deck", title: "Right" }] as const;
export const FRAMES = [{ id: "none", title: "None" }, { id: "window", title: "Windows" }, { id: "panel", title: "Panel" }] as const;
export const CARDS = [{ id: "cover", title: "Covers" }, { id: "slot", title: "Slots" }, { id: "record", title: "Records" }, { id: "photo", title: "Photos" }, { id: "icon", title: "Icons" }, { id: "line", title: "Text only" }] as const;
export const COVERS = [{ id: "usual", title: "As they are" }, { id: "pixel", title: "Pixels" }, { id: "dither", title: "Pixels in your colors" }, { id: "tone", title: "In your colors" }] as const;
export const FEATURES = [{ id: "color", title: "Colorful" }, { id: "plain", title: "Plain" }, { id: "menu", title: "Menu" }] as const;
/** What the app calls its places. */
export const WORDS = [{ key: "home", title: "Home" }, { key: "search", title: "Search" }, { key: "mix", title: "Mix" }, { key: "library", title: "Your Library" }, { key: "greeting", title: "Greeting" }] as const;
export type WordKey = (typeof WORDS)[number]["key"];
const idsOf = <T extends { id: string }>(list: readonly T[]) => list.map(({ id }) => id) as [T["id"], ...T["id"][]];

const usualLayout = { nav: "side", player: "bar", frame: "none", cards: "cover", covers: "usual", features: "color", pixelIcons: false } as const;
const usualWords: Record<WordKey, string> = { home: "", search: "", mix: "", library: "", greeting: "" };

export const themeSchema = z.object({
  name: z.string().trim().min(1).max(40),
  colors: z.object(Object.fromEntries(COLORS.map(({ key }) => [key, hex])) as Record<ThemeColor, typeof hex>),
  font: z.enum(fontIds).catch("usual"),
  heading: z.enum(fontIds).catch("usual"),
  /** 0 is square, 1 is Mint's own shape. */
  roundness: between(0, 2, 1),
  /** How far apart things sit, and how big text is. */
  spacing: between(0.85, 1.2, 1),
  textSize: between(0.85, 1.25, 1),
  iconWeight: between(1, 3.5, 2),
  sharpIcons: z.boolean().catch(false),
  edge: z.enum(idsOf(EDGES)).catch("soft"),
  texture: z.enum(idsOf(TEXTURES)).catch("none"),
  textureStrength: between(0, 1, 0.5),
  /** Pages take their colours from the music ("art") or keep the theme's own ("theme"). */
  backdrop: z.enum(["art", "theme"]).catch("art"),
  glow: z.array(hex).max(3).catch([]),
  /** What the app calls itself, and an emoji in place of Mint's leaf. */
  app: z.object({ name: z.string().trim().min(1).max(24).catch("Mint"), mark: z.string().trim().max(8).catch("") }).catch({ name: "Mint", mark: "" }),
  look: z.enum(idsOf(LOOKS)).catch("plain"),
  layout: z.object({
    nav: z.enum(idsOf(NAVS)).catch("side"), player: z.enum(idsOf(PLAYERS)).catch("bar"), frame: z.enum(idsOf(FRAMES)).catch("none"),
    cards: z.enum(idsOf(CARDS)).catch("cover"), covers: z.enum(idsOf(COVERS)).catch("usual"), features: z.enum(idsOf(FEATURES)).catch("color"),
    pixelIcons: z.boolean().catch(false),
  }).catch(() => ({ ...usualLayout })),
  words: z.object(Object.fromEntries(WORDS.map(({ key }) => [key, z.string().trim().max(30).catch("")])) as Record<WordKey, z.ZodCatch<z.ZodString>>).catch(() => ({ ...usualWords })),
  /** The browser and desktop app only. Other people's themes are used without it. */
  css: z.string().max(20_000).catch(""),
});
export type Theme = z.infer<typeof themeSchema>;

const make = ({ layout, words, ...theme }: Omit<Partial<Theme>, "layout" | "words"> & Pick<Theme, "name" | "colors"> & { layout?: Partial<Theme["layout"]>; words?: Partial<Theme["words"]> }): Theme => ({
  font: "usual", heading: "usual", roundness: 1, spacing: 1, textSize: 1, iconWeight: 2, sharpIcons: false, edge: "soft", texture: "none",
  textureStrength: 0.5, backdrop: "art", glow: [], app: { name: "Mint", mark: "" }, css: "", look: "plain", layout: { ...usualLayout, ...layout }, words: { ...usualWords, ...words }, ...theme,
});

export const mintTheme = make({
  name: "Mint",
  colors: { bg: "#111314", surface: "#191d20", elevated: "#252b2e", hover: "#343d40", line: "#424e50", text: "#f4f6f1", muted: "#b0bbb1", accent: "#3fe0a0", ink: "#04140d", danger: "#ff7a6b" },
});

/** Comes with Mint. Their art is drawn for Mint (`apps/web/scripts/draw-looks.py`, `looks.css`); nothing is copied from a game or a system. */
export const THEMES: { id: string; about: string; theme: Theme }[] = [
  { id: "mint", about: "Colors from your music", theme: mintTheme },
  { id: "blocks", about: "A hotbar, a chest and a morning outside", theme: make({
    name: "Blocks", look: "blocks", font: "block", heading: "block", textSize: 0.9, roundness: 0, edge: "bevel", backdrop: "theme", sharpIcons: true, iconWeight: 2.5,
    layout: { nav: "dock", player: "bar", frame: "panel", cards: "slot", covers: "pixel", features: "menu", pixelIcons: true },
    words: { home: "Spawn", search: "Explore", mix: "Jukebox", library: "Chest", greeting: "BLOCKBOX" }, app: { name: "Blockbox", mark: "⛏️" },
    colors: { bg: "#c6c6c6", surface: "#c6c6c6", elevated: "#b4b4b4", hover: "#dcdcf0", line: "#8b8b8b", text: "#2b2b2b", muted: "#474747", accent: "#2f6b1c", ink: "#ffffff", danger: "#a01818" } }) },
  { id: "desktop95", about: "Windows, a taskbar and a CD player", theme: make({
    name: "Desktop 95", look: "desktop95", roundness: 0, edge: "bevel", backdrop: "theme", spacing: 0.92, sharpIcons: true, iconWeight: 2.25,
    layout: { nav: "dock", player: "deck", frame: "window", cards: "icon", covers: "pixel", features: "menu" },
    words: { home: "Start", search: "Find", mix: "Mixer", library: "My Music" }, app: { name: "Media Center", mark: "💿" },
    colors: { bg: "#c0c0c0", surface: "#ffffff", elevated: "#c0c0c0", hover: "#d6d6e8", line: "#808080", text: "#000000", muted: "#3c3c3c", accent: "#000080", ink: "#ffffff", danger: "#a80000" } }) },
  { id: "terminal", about: "Only text, on a warm old screen", theme: make({
    name: "Terminal", look: "terminal", font: "terminal", heading: "terminal", roundness: 0, backdrop: "theme", textSize: 1.2, sharpIcons: true, iconWeight: 1.5,
    layout: { nav: "top", cards: "line", covers: "dither", features: "menu", pixelIcons: true }, words: { home: "home", search: "find", mix: "mix", library: "library", greeting: "welcome back" }, app: { name: "mint.sh", mark: ">_" },
    colors: { bg: "#050803", surface: "#050803", elevated: "#101a0b", hover: "#1c3012", line: "#2f5a22", text: "#b6ff9c", muted: "#73b95d", accent: "#7dff57", ink: "#04140a", danger: "#ffb02e" } }) },
  { id: "pocket", about: "A handheld with a four-color screen", theme: make({
    name: "Pocket", look: "pocket", font: "pixel", heading: "pixel", roundness: 0, backdrop: "theme", sharpIcons: true, iconWeight: 2.5,
    layout: { player: "deck", cards: "slot", covers: "dither", features: "menu", pixelIcons: true }, words: { library: "Library", greeting: "PRESS START" }, app: { name: "PocketTunes", mark: "" },
    colors: { bg: "#b7c96a", surface: "#c4d478", elevated: "#a9bd5c", hover: "#98ad4f", line: "#50702f", text: "#16300f", muted: "#2b4a1c", accent: "#16300f", ink: "#d3e08c", danger: "#5a1a0f" } }) },
  { id: "hifi", about: "Walnut, cream and a turning record", theme: make({
    name: "Hi-Fi", look: "hifi", font: "serif", heading: "serif", roundness: 0.5, backdrop: "theme", iconWeight: 1.75,
    layout: { nav: "top", player: "deck", cards: "record", features: "plain" }, words: { home: "Listen", search: "Find", mix: "Mix", library: "Collection" }, app: { name: "The Listening Room", mark: "" },
    colors: { bg: "#efe6d4", surface: "#f7f0e2", elevated: "#e7dbc3", hover: "#dccdaf", line: "#c3ae88", text: "#2a1a0e", muted: "#644c35", accent: "#9a3b12", ink: "#fff6e6", danger: "#a1260f" } }) },
  { id: "arcade", about: "Insert coin, drive into the sun", theme: make({
    name: "Arcade", look: "arcade", font: "round", heading: "wide", roundness: 0.2, backdrop: "theme", iconWeight: 2,
    layout: { nav: "top", player: "float", features: "plain" }, words: { home: "Play", search: "Scan", mix: "Versus", library: "Garage", greeting: "NIGHT DRIVE" }, app: { name: "NIGHT DRIVE", mark: "" },
    colors: { bg: "#0a0318", surface: "#12062a", elevated: "#231048", hover: "#371a6b", line: "#8a3be0", text: "#ffffff", muted: "#d3b5f5", accent: "#ff3fa4", ink: "#1e0012", danger: "#ffb14a" } }) },
  { id: "press", about: "Today's music, in print", theme: make({
    name: "The Press", look: "press", font: "serif", heading: "serif", roundness: 0, backdrop: "theme", iconWeight: 1.5,
    layout: { nav: "top", covers: "tone", features: "plain" }, words: { home: "Front Page", search: "Search", mix: "The Mix", library: "Archive", greeting: "The Daily Record" }, app: { name: "The Daily Record", mark: "" },
    colors: { bg: "#f6f2e9", surface: "#f6f2e9", elevated: "#eae4d6", hover: "#ded6c4", line: "#8d8677", text: "#151310", muted: "#504a40", accent: "#a3161a", ink: "#ffffff", danger: "#a3161a" } }) },
];

/** A theme from anywhere, or null when it isn't one. */
export function readTheme(value: unknown): Theme | null {
  const result = themeSchema.safeParse(value);
  return result.success ? result.data : null;
}

/** Someone else's theme changes how Mint looks, never what its pages do. */
export const withoutCode = (theme: Theme): Theme => theme.css ? { ...theme, css: "" } : theme;

const rgb = (color: string) => [1, 3, 5].map((at) => parseInt(color.slice(at, at + 2), 16)) as [number, number, number];
const toHex = (values: number[]) => `#${values.map((value) => Math.max(0, Math.min(255, Math.round(value))).toString(16).padStart(2, "0")).join("")}`;
export const mixColor = (from: string, to: string, share: number) => { const a = rgb(from), b = rgb(to); return toHex(a.map((value, at) => value + (b[at]! - value) * share)); };

function luminance(color: string) {
  const [r, g, b] = rgb(color).map((value) => { const part = value / 255; return part <= 0.04045 ? part / 12.92 : ((part + 0.055) / 1.055) ** 2.4; });
  return 0.2126 * r! + 0.7152 * g! + 0.0722 * b!;
}
/** From 1 (the same) to 21 (black on white). Text needs 4.5 to be read comfortably. */
export function contrast(one: string, other: string) {
  const [low, high] = [luminance(one), luminance(other)].sort((a, b) => a - b);
  return (high! + 0.05) / (low! + 0.05);
}
/** Light pages carry dark text, so white scrims and labels have to turn. */
export const isLight = ({ colors }: Pick<Theme, "colors">) => luminance(colors.surface) > 0.3;

/** What someone making a theme should know before they can't read their own settings. */
export function hardToRead({ colors }: Theme): string[] {
  const pairs: [ThemeColor, ThemeColor, string][] = [
    ["text", "surface", "Text is hard to read on pages"], ["text", "bg", "Text is hard to read on the sidebar"], ["text", "elevated", "Text is hard to read on cards"],
    ["muted", "surface", "Quiet text is hard to read on pages"], ["muted", "bg", "Quiet text is hard to read on the sidebar"], ["ink", "accent", "Text on buttons is hard to read"],
  ];
  return pairs.filter(([text, on]) => contrast(colors[text], colors[on]) < 4.5).map(([, , problem]) => problem);
}

/** The inner shadow that gives cards and buttons their edge; browsers and React Native write it the same way. */
export function edgeShadow({ edge, colors }: Theme): string | null {
  if (edge === "bevel") return "inset 2px 2px 0px rgba(255,255,255,0.45), inset -2px -2px 0px rgba(0,0,0,0.45)";
  if (edge === "line") return `inset 0px 0px 0px 1px ${colors.line}`;
  if (edge === "glow") return `inset 0px 0px 0px 1px ${colors.accent}88, 0px 0px 14px ${colors.accent}55`;
  return null;
}

/** The same noise every time, so a texture never flickers between pages. */
function dice(seed: number) {
  return () => { seed = (seed + 0x6d2b79f5) | 0; let t = Math.imul(seed ^ (seed >>> 15), 1 | seed); t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t; return ((t ^ (t >>> 14)) >>> 0) / 4294967296; };
}
const round = (value: number) => Math.round(value * 100) / 100;

/** The texture as one SVG tile that repeats without a seam. */
export function tile(theme: Theme): { body: string; size: number } | null {
  const { texture, textureStrength: strength, colors } = theme, roll = dice(7);
  if (texture === "none" || strength <= 0) return null;
  const soft = round(strength * 0.4);
  switch (texture) {
    case "blocks": {
      const cell = 8, cells = 16, light = mixColor(colors.bg, "#c9925c", 0.45), dark = mixColor(colors.bg, "#000000", 0.55);
      const paths: Record<string, string> = {};
      for (let y = 0; y < cells; y++) for (let x = 0; x < cells; x++) {
        const at = roll(), fill = at < 0.28 ? dark : at < 0.5 ? mixColor(colors.bg, dark, 0.5) : at > 0.86 ? light : at > 0.64 ? mixColor(colors.bg, light, 0.5) : "";
        if (fill) paths[fill] = `${paths[fill] ?? ""}M${x * cell} ${y * cell}h${cell}v${cell}h-${cell}z`;
      }
      return { size: cell * cells, body: Object.entries(paths).map(([fill, d]) => `<path fill="${fill}" fill-opacity="${round(strength)}" d="${d}"/>`).join("") };
    }
    case "grid": return { size: 48, body: `<path d="M0 .5H48M.5 0V48" stroke="${colors.accent}" stroke-opacity="${soft}" fill="none"/>` };
    case "scanlines": return { size: 4, body: `<rect width="4" height="2" fill="#000000" fill-opacity="${strength}"/><rect y="2" width="4" height="2" fill="${colors.accent}" fill-opacity="${round(strength * 0.08)}"/>` };
    case "dots": return { size: 18, body: `<circle cx="9" cy="9" r="2" fill="${colors.line}" fill-opacity="${strength}"/>` };
    case "checker": return { size: 48, body: `<path d="M0 0h24v24H0zM24 24h24v24H24z" fill="${colors.line}" fill-opacity="${soft}"/>` };
    case "paper": {
      const specks = Array.from({ length: 90 }, () => `M${round(roll() * 158)} ${round(roll() * 158)}h${round(0.6 + roll() * 1.4)}v1h-1z`).join("");
      const lines = Array.from({ length: 5 }, (_, row) => `M0 ${row * 32 + 31.5}H160`).join("");
      return { size: 160, body: `<path d="${specks}" fill="${colors.text}" fill-opacity="${round(strength * 0.25)}"/><path d="${lines}" stroke="${colors.accent}" stroke-opacity="${round(strength * 0.22)}" fill="none"/>` };
    }
    case "wood": {
      const grain = Array.from({ length: 22 }, (_, at) => { const y = round(at * 10.9 + roll() * 6), bend = round(2 + roll() * 7); return `<path d="M0 ${y}C60 ${round(y - bend)} 180 ${round(y + bend)} 240 ${y}" stroke="${at % 3 ? "#000000" : colors.line}" stroke-opacity="${round(strength * (0.25 + roll() * 0.4))}" stroke-width="${round(0.6 + roll() * 2.2)}" fill="none"/>`; });
      return { size: 240, body: grain.join("") };
    }
    case "stars": return { size: 320, body: Array.from({ length: 70 }, () => `<circle cx="${round(4 + roll() * 312)}" cy="${round(4 + roll() * 312)}" r="${round(0.4 + roll() ** 4 * 1.8)}" fill="${roll() > 0.85 ? colors.accent : "#ffffff"}" fill-opacity="${round(strength * (0.3 + roll() * 0.7))}"/>`).join("") };
  }
}

/** A theme someone pasted: the plain JSON, or an AI's answer around it. */
export function themeFromText(text: string): Theme | null {
  const from = text.indexOf("{"), to = text.lastIndexOf("}");
  if (from < 0 || to <= from) return null;
  try {
    const value = JSON.parse(text.slice(from, to + 1)) as { theme?: unknown };
    return readTheme(value) ?? readTheme(value.theme);
  } catch { return null; }
}

const ids = (list: readonly { id: string }[]) => list.map(({ id }) => id).join(", ");

/** What to ask an AI for a theme. It answers with JSON that `themeFromText` reads. */
export const themeBrief = (wish: string) => `Make a theme for a music app. What I want: ${wish.trim() || "surprise me with something bold"}

Answer with one JSON object and nothing else, in exactly this shape:
${JSON.stringify({ ...THEMES[1]!.theme, css: "" }, null, 2)}

Rules:
- "colors" are #rrggbb. "bg" is behind everything, "surface" is the page, "elevated" is cards and buttons, "hover" is a card under the pointer, "accent" is the main button and "ink" is the text on it.
- "text" and "muted" need a contrast of at least 4.5 on "surface", and "text" also on "elevated". "ink" needs 4.5 on "accent". A light theme with dark text is fine.
- "font" and "heading": ${FONTS.map(({ id }) => id).join(", ")}.
- "edge": ${EDGES.map(({ id }) => id).join(", ")}. "texture": ${TEXTURES.map(({ id }) => id).join(", ")}. "textureStrength" is 0 to 1.
- "roundness" is 0 (square) to 2, "spacing" 0.85 to 1.2, "textSize" 0.85 to 1.25, "iconWeight" 1 to 3.5.
- "backdrop" is "theme" to use your own background, or "art" to take colors from album covers. "glow" is up to three colors that shine softly behind the page.
- "app" renames the app: "name" up to 24 characters, "mark" one emoji as its logo.
- "layout" moves things: "nav" ${ids(NAVS)} (where the places are), "player" ${ids(PLAYERS)}, "frame" ${ids(FRAMES)}, "cards" ${ids(CARDS)}, "covers" ${ids(COVERS)} (redraws album art), "features" ${ids(FEATURES)}, "pixelIcons" true or false. Be bold with these: they change the app more than colors do.
- "look" adds hand-drawn art made for one theme: ${ids(LOOKS)}. Use "plain" unless the wish clearly matches one.
- "words" renames the places: ${WORDS.map(({ key }) => key).join(", ")}. "greeting" is the big title on the first page. Up to 30 characters, or empty to keep the usual ones.
- "css" may stay empty. If you use it, it is plain CSS for the web app: no @import and no web addresses.
`;

/** Dark to light: the four colours a cover is redrawn in. */
export function coverInks({ colors: c }: Theme): string[] {
  const bright = (color: string) => [0.3, 0.59, 0.11].reduce((sum, share, at) => sum + share * parseInt(color.slice(1 + at * 2, 3 + at * 2), 16), 0);
  const [dark, light] = bright(c.text) < bright(c.surface) ? [c.text, c.surface] : [c.bg, c.text];
  return [dark, mixColor(dark, light, 0.36), mixColor(dark, light, 0.7), light];
}
