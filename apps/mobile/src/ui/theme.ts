import { StyleSheet } from "react-native";
import { edgeShadow, isLight, mintTheme, mixColor, type Theme } from "@mint/client/theme";

/** Mint's own colours, as in apps/web/src/browser/globals.css. A theme fills this same object with its own. */
const MINT = {
  bg: "#111314", surface: "#191d20", raised: "#252b2e", elevated: "#252b2e", hover: "#343d40", text: "#f4f6f1",
  muted: "#b0bbb1", faint: "#a0ada3", mint: "#3fe0a0", mintStrong: "#5cf0b4", line: "#424e50", danger: "#ff7a6b", warn: "#f5c86b", ink: "#04140d",
  /** Sheets that slide up, the plainest text there is, and text on top of that colour. */
  sheet: "#212527", strong: "#ffffff", onStrong: "#000000",
};
/** Read these while drawing or inside `styles(…)`; a copy made when a file loads would miss a change of theme. */
export const colors = { ...MINT };
let theme: Theme = mintTheme, version = 0;
const tables: (() => void)[] = [], listeners = new Set<() => void>();
export const worn = () => theme;
export const themeVersion = () => version;
export const onTheme = (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; };
const same = (one: Theme, other: Theme) => JSON.stringify(one) === JSON.stringify(other);

/** The plainest text colour, thinned out: white over dark themes, ink over light ones. */
export function tint(opacity: number) {
  const [r, g, b] = [1, 3, 5].map(at => parseInt(colors.strong.slice(at, at + 2), 16));
  return `rgba(${r},${g},${b},${opacity})`;
}

type Table = Record<string, Record<string, unknown>>;
const SPACE = /^(padding|margin|gap|rowGap|columnGap)/;
const RADIUS = /^border.*Radius$/;
/** Corners, distances and edges of a theme, for every style at once. */
function shaped(table: Table): Table {
  const edge = edgeShadow(theme), fills = [colors.raised, colors.hover, colors.mint, colors.sheet];
  return Object.fromEntries(Object.entries(table).map(([name, style]) => {
    const next: Record<string, unknown> = Object.fromEntries(Object.entries(style).map(([key, value]) =>
      [key, typeof value !== "number" ? value : RADIUS.test(key) ? value * theme.roundness : SPACE.test(key) ? value * theme.spacing : value]));
    if (edge && style.borderRadius !== undefined && fills.includes(style.backgroundColor as string)) next.boxShadow = edge;
    return [name, next];
  }));
}

/** `StyleSheet.create`, made again whenever the theme changes. */
export function styles<T extends StyleSheet.NamedStyles<T> | StyleSheet.NamedStyles<any>>(make: () => T & StyleSheet.NamedStyles<any>): T {
  const table = {} as T;
  const fill = () => { Object.assign(table, StyleSheet.create(same(theme, mintTheme) ? make() : shaped(make() as unknown as Table) as unknown as T)); };
  fill();
  tables.push(fill);
  return table;
}

/** Puts a theme on the whole app. Whoever draws the app draws it again (`onTheme`). */
export function applyTheme(next: Theme) {
  if (same(theme, next)) return;
  theme = next;
  const { colors: c } = next, light = isLight(next);
  Object.assign(colors, same(next, mintTheme) ? MINT : {
    bg: c.bg, surface: c.surface, raised: c.elevated, elevated: c.elevated, hover: c.hover, text: c.text, muted: c.muted, faint: c.muted,
    mint: c.accent, mintStrong: c.accent, line: c.line, danger: c.danger, /* As on the web: yellow can't be read on paper. */ warn: light ? mixColor(c.danger, c.text, 0.38) : MINT.warn, ink: c.ink, sheet: c.surface, strong: light ? c.text : "#ffffff", onStrong: light ? c.surface : "#000000",
  });
  tables.forEach(fill => fill());
  version++;
  listeners.forEach(listener => listener());
}

/** Shared page layout styles. */
export const s = styles(() => ({
  grow: { flex: 1, minWidth: 0 },
  list: { paddingBottom: 42 },
  searchTitle: { color: colors.text, fontSize: 30, fontWeight: "800", letterSpacing: -0.6, paddingHorizontal: 20, paddingTop: 20, paddingBottom: 16 },
  heading: { color: colors.text, fontWeight: "800", fontSize: 21, letterSpacing: -0.5 },
  label: { color: colors.text, fontWeight: "600", fontSize: 15 },
  muted: { color: colors.muted, fontSize: 14, lineHeight: 20 },
  rank: { color: colors.muted, fontWeight: "700", fontSize: 16, width: 28, marginRight: 8, textAlign: "center", fontVariant: ["tabular-nums"] },
  space: { marginHorizontal: 16, marginTop: 20, marginBottom: 10, gap: 4 },
  inline: { flexDirection: "row", alignItems: "center" },
  actions: { flexDirection: "row", alignItems: "center", flexWrap: "wrap", marginHorizontal: 16, marginVertical: 8, gap: 10 },
  song: { flexDirection: "row", alignItems: "center", paddingHorizontal: 16, paddingVertical: 8, gap: 10 },
  chips: { paddingHorizontal: 16, paddingVertical: 10, gap: 8 },
  chip: { paddingHorizontal: 16, minHeight: 44, justifyContent: "center", borderRadius: 25, backgroundColor: colors.raised },
  rail: { paddingHorizontal: 16, gap: 12, paddingBottom: 4 },
  card: { width: 132, gap: 5 },
}));
