/** Stations and their generated covers: the same data and the same drawing on web and mobile. */

export const COVER_PATTERNS = [
  "rings", "diamond", "waves", "sunburst", "stripes", "bars", "orbit", "dots", "arches", "grid",
  "sunset", "moon", "stars", "mountains", "skyline", "palms", "zigzag", "checker", "scales", "hexagons",
  "triangles", "tunnel", "spiral", "vinyl", "waveform", "cassette", "disco", "flower", "leaves", "hearts",
  "bolt", "confetti", "clouds", "blobs", "ripples", "weave",
] as const;
export type CoverPattern = typeof COVER_PATTERNS[number];
export type Cover = {
  /** Large text; line breaks are kept. */ title: string;
  /** Small text in the corner. */ caption: string;
  /** Background. */ paper: string;
  /** Text. */ ink: string;
  /** Pattern. */ accent: string;
  pattern: CoverPattern;
  /** Optional artwork washed into the background. */ photo?: string | null;
};

/** Paper, ink and accent that read well together. */
export const COVER_PALETTES: readonly (readonly [paper: string, ink: string, accent: string])[] = [
  ["#c2ed78", "#183921", "#8fd14f"], ["#bdb0ed", "#291b4a", "#8d7be0"], ["#f1a793", "#471c2a", "#e0705a"], ["#293575", "#fff1df", "#5566c9"],
  ["#e8c35f", "#3b2816", "#d9902f"], ["#9ec6e7", "#152c47", "#5b9bd5"], ["#ff5d8f", "#2a0a1c", "#ffb03a"], ["#12343b", "#f4e9cd", "#e1b382"],
  ["#ff8a3d", "#2b1206", "#ffd166"], ["#1b1b3a", "#f7f3ff", "#b14aed"], ["#3fe0a0", "#06281c", "#0b8f74"], ["#f4f1de", "#3d405b", "#e07a5f"],
  ["#0d1b2a", "#e0fbfc", "#ee6c4d"], ["#3a0ca3", "#fdf0ff", "#f72585"], ["#fefae0", "#283618", "#bc6c25"], ["#111111", "#ffffff", "#e63946"],
];

export function coverFrom(index: number, title: string, caption: string, photo?: string | null): Cover {
  const [paper, ink, accent] = COVER_PALETTES[index % COVER_PALETTES.length]!;
  return { title, caption, paper, ink, accent, pattern: COVER_PATTERNS[index % COVER_PATTERNS.length]!, photo };
}

type Paint = "accent" | "paper";
/** Shapes in a 300×300 box. Circles and paths only, so SVG and react-native-svg draw them the same way. */
export type CoverShape = { opacity?: number } & (
  | { cx: number; cy: number; r: number; fill?: Paint; stroke?: Paint; width?: number }
  | { d: string; fill?: Paint; stroke?: Paint; width?: number });

const five = [0, 1, 2, 3, 4];
const times = <T>(count: number, make: (n: number) => T) => Array.from({ length: count }, (_, n) => make(n));
const at = (cx: number, cy: number, r: number, angle: number) => `${Math.round((cx + Math.cos(angle) * r) * 10) / 10} ${Math.round((cy + Math.sin(angle) * r) * 10) / 10}`;
/** A closed shape through points around a centre; `inner` makes it a star. */
const polygon = (cx: number, cy: number, r: number, sides: number, turn = -Math.PI / 2, inner?: number) => {
  const count = inner ? sides * 2 : sides;
  return `M${times(count, (n) => at(cx, cy, inner && n % 2 ? inner : r, turn + (n * 2 * Math.PI) / count)).join(" L")}Z`;
};
const heart = (x: number, y: number, s: number) => `M${x} ${y + s * 0.9} C${x - s * 1.5} ${y - s * 0.1} ${x - s * 0.8} ${y - s * 1.1} ${x} ${y - s * 0.35} C${x + s * 0.8} ${y - s * 1.1} ${x + s * 1.5} ${y - s * 0.1} ${x} ${y + s * 0.9}Z`;
/** A steady spread of values from 0 to 1, so scattered shapes land in the same place every time. */
const scatter = (n: number) => { const value = Math.sin(n * 127.1 + 11.7) * 43758.5453; return value - Math.floor(value); };
const SHAPES: Record<CoverPattern, () => CoverShape[]> = {
  rings: () => five.map((n) => ({ cx: 282, cy: 266, r: 48 + n * 27, stroke: "accent", width: 10 })),
  diamond: () => [{ d: "M-20 260 150 90 320 260 150 430Z", fill: "accent" }, { cx: 150, cy: 260, r: 70, fill: "paper" }, { cx: 150, cy: 260, r: 38, fill: "accent" }],
  waves: () => five.map((n) => ({ d: `M-30 ${180 + n * 28} Q80 ${75 + n * 28} 170 ${180 + n * 28} T340 ${180 + n * 28}`, stroke: "accent", width: 12 })),
  sunburst: () => [...Array.from({ length: 13 }, (_, n): CoverShape => {
    const at = (angle: number) => `${Math.round(150 + Math.cos(angle) * 420)} ${Math.round(310 + Math.sin(angle) * 420)}`;
    const start = Math.PI + (n * Math.PI) / 13;
    return { d: `M150 310 L${at(start)} L${at(start + Math.PI / 26)}Z`, fill: "accent" };
  }), { cx: 150, cy: 310, r: 92, fill: "paper" }, { cx: 150, cy: 310, r: 72, fill: "accent" }],
  stripes: () => Array.from({ length: 7 }, (_, n) => ({ d: `M${60 + n * 52} 330 L${300 + n * 52} 60`, stroke: "accent", width: 20 })),
  bars: () => [70, 130, 95, 175, 120, 205, 150, 90].map((height, n) => ({ d: `M${n * 38 + 4} 310 V${310 - height} a13 13 0 0 1 26 0 V310Z`, fill: "accent" })),
  orbit: () => [
    ...[62, 112, 164].map((r): CoverShape => ({ cx: 225, cy: 235, r, stroke: "accent", width: 4 })),
    { cx: 225, cy: 235, r: 34, fill: "accent" }, { cx: 163, cy: 235, r: 13, fill: "accent" }, { cx: 271, cy: 133, r: 18, fill: "accent" }, { cx: 84, cy: 320, r: 22, fill: "accent" },
  ],
  dots: () => Array.from({ length: 49 }, (_, n) => ({ cx: 18 + (n % 7) * 44, cy: 18 + Math.floor(n / 7) * 44, r: 2 + ((n % 7) + Math.floor(n / 7)) * 1.5, fill: "accent" as const })),
  arches: () => [40, 76, 112, 148].map((r) => ({ d: `M${205 - r} 310 V${250} a${r} ${r} 0 0 1 ${r * 2} 0 V310`, stroke: "accent", width: 18 })),
  grid: () => [
    { cx: 150, cy: 192, r: 78, fill: "accent" }, { d: "M0 196 H300 V300 H0Z", fill: "paper" },
    ...[196, 208, 226, 252, 288].map((y): CoverShape => ({ d: `M0 ${y} H300`, stroke: "accent", width: 3 })),
    ...[-4, -3, -2, -1, 0, 1, 2, 3, 4].map((n): CoverShape => ({ d: `M${150 + n * 26} 196 L${150 + n * 95} 304`, stroke: "accent", width: 3 })),
  ],
  sunset: () => [
    { cx: 190, cy: 205, r: 92, fill: "accent" },
    ...times(6, (n): CoverShape => ({ d: `M80 ${188 + n * 19} H300`, stroke: "paper", width: 3 + n * 2 })),
  ],
  moon: () => [
    { cx: 205, cy: 205, r: 84, fill: "accent" }, { cx: 168, cy: 182, r: 74, fill: "paper" },
    ...[[46, 226, 9], [104, 268, 13], [262, 96, 10], [150, 150, 6], [28, 150, 5], [72, 190, 4]].map(([x, y, r]): CoverShape => ({ d: polygon(x!, y!, r!, 4, 0, r! * 0.3), fill: "accent" })),
  ],
  stars: () => [[222, 218, 78], [78, 244, 36], [276, 98, 24], [140, 152, 16], [26, 170, 13], [152, 284, 14], [292, 290, 20]].map(([x, y, r], n): CoverShape => ({ d: polygon(x!, y!, r!, 5, -Math.PI / 2 + n * 0.3, r! * 0.45), fill: "accent" })),
  mountains: () => [
    { cx: 214, cy: 142, r: 34, fill: "accent" },
    { d: "M-10 300 L70 190 L122 246 L196 162 L310 300Z", fill: "accent", opacity: 0.45 },
    { d: "M-10 310 L48 250 L96 286 L168 210 L236 276 L272 244 L310 280 V310Z", fill: "accent" },
  ],
  skyline: () => [
    ...[[0, 92, 40], [44, 138, 30], [78, 74, 44], [126, 168, 34], [164, 112, 40], [208, 196, 32], [244, 126, 56]].map(([x, height, width]): CoverShape => ({ d: `M${x} 300 V${300 - height!} H${x! + width!} V300Z`, fill: "accent" })),
    { d: "M224 106 V78", stroke: "accent", width: 5 },
    ...times(22, (n): CoverShape => ({ d: `M${[8, 52, 134, 172, 216, 254, 276][n % 7]} ${212 + Math.floor(n / 7) * 24} h10 v10 h-10Z`, fill: "paper" })),
  ],
  palms: () => [
    { cx: 88, cy: 244, r: 58, fill: "accent", opacity: 0.5 },
    ...[[214, 150, 1], [142, 204, 0.62]].flatMap(([x, y, s]): CoverShape[] => [
      { d: `M${x} ${y} Q${x! + 16 * s!} ${y! + 80 * s!} ${x! - 4 * s!} 310`, stroke: "accent", width: 11 * s! },
      ...[[-84, 18], [-66, -34], [-14, -58], [48, -48], [84, 2], [62, 46]].map(([dx, dy]): CoverShape => ({
        d: `M${x} ${y} Q${x! + dx! * 0.5 * s!} ${y! + (dy! - 46) * s!} ${x! + dx! * s!} ${y! + dy! * s!} Q${x! + dx! * 0.45 * s!} ${y! + (dy! - 14) * s!} ${x} ${y}Z`, fill: "accent" })),
    ]),
  ],
  zigzag: () => times(6, (n) => ({ d: `M-20 ${150 + n * 32} ${times(9, (k) => `L${k * 42 - 20} ${150 + n * 32 + (k % 2 ? -28 : 14)}`).join(" ")}`, stroke: "accent", width: 11 })),
  checker: () => times(32, (n): CoverShape => {
    const row = Math.floor(n / 4), column = (n % 4) * 2 + (row % 2);
    return { d: `M${column * 38 - 2} ${row * 38} h38 v38 h-38Z`, fill: "accent", opacity: 0.15 + row * 0.12 };
  }),
  scales: () => times(6, (row) => times(7, (n): CoverShape[] => {
    const x = n * 56 - (row % 2 ? 28 : 0), y = 170 + row * 28;
    return [{ cx: x, cy: y, r: 30, fill: "paper" }, { cx: x, cy: y, r: 25, stroke: "accent", width: 6 }, { cx: x, cy: y, r: 11, fill: "accent" }];
  })).flat(2),
  hexagons: () => times(20, (n): CoverShape => {
    const row = Math.floor(n / 4), x = (n % 4) * 88 + (row % 2 ? 44 : 0) + 10, y = 34 + row * 66;
    return n % 3 === 0 ? { d: polygon(x, y, 42, 6), fill: "accent", opacity: 0.8 } : { d: polygon(x, y, 40, 6), stroke: "accent", width: 5 };
  }),
  triangles: () => times(40, (n): CoverShape => {
    const row = Math.floor(n / 8), x = (n % 8) * 40 - 10, y = row * 64 - 8, up = (n + row) % 2 === 0;
    return { d: up ? `M${x} ${y + 64} L${x + 40} ${y} L${x + 80} ${y + 64}Z` : `M${x} ${y} L${x + 40} ${y + 64} L${x + 80} ${y}Z`, fill: "accent", opacity: 0.12 + scatter(n) * 0.75 };
  }),
  tunnel: () => times(7, (n) => ({ d: polygon(190, 195, 26 + n * 34, 4, Math.PI / 4 + n * 0.16), stroke: "accent", width: 5 + n * 1.6 })),
  spiral: () => [{ d: `M${times(150, (n) => at(195, 200, 4 + n * 1.25, n * 0.21)).join(" L")}`, stroke: "accent", width: 11 }],
  vinyl: () => [
    { cx: 205, cy: 205, r: 132, fill: "accent" }, ...times(5, (n): CoverShape => ({ cx: 205, cy: 205, r: 120 - n * 14, stroke: "paper", width: 2 })),
    { cx: 205, cy: 205, r: 42, fill: "paper" }, { cx: 205, cy: 205, r: 30, fill: "accent" }, { cx: 205, cy: 205, r: 7, fill: "paper" },
  ],
  waveform: () => times(20, (n): CoverShape => {
    const height = 12 + Math.abs(Math.sin(n * 0.55) * Math.cos(n * 0.23 + 0.5)) * 92;
    return { d: `M${8 + n * 15} ${205 - height} a4.5 4.5 0 0 1 9 0 V${205 + height} a4.5 4.5 0 0 1 -9 0Z`, fill: "accent" };
  }),
  cassette: () => [
    { d: "M42 142 h216 a18 18 0 0 1 18 18 v106 a18 18 0 0 1 -18 18 h-216 a18 18 0 0 1 -18 -18 v-106 a18 18 0 0 1 18 -18Z", fill: "accent" },
    { d: "M70 168 h160 a12 12 0 0 1 12 12 v34 a12 12 0 0 1 -12 12 h-160 a12 12 0 0 1 -12 -12 v-34 a12 12 0 0 1 12 -12Z", fill: "paper" },
    ...[96, 204].flatMap((cx): CoverShape[] => [{ cx, cy: 197, r: 21, fill: "accent" }, { cx, cy: 197, r: 9, fill: "paper" }]),
    { d: "M88 284 L104 246 H196 L212 284Z", fill: "paper" }, { cx: 126, cy: 266, r: 6, fill: "accent" }, { cx: 174, cy: 266, r: 6, fill: "accent" },
  ],
  disco: () => [
    { d: "M196 0 V96", stroke: "accent", width: 4 }, { cx: 196, cy: 190, r: 96, fill: "accent" },
    ...[-60, -32, 0, 32, 60].map((dy): CoverShape => { const half = Math.sqrt(96 * 96 - dy * dy); return { d: `M${196 - half} ${190 + dy} Q196 ${190 + dy * 1.22} ${196 + half} ${190 + dy}`, stroke: "paper", width: 4 }; }),
    ...[-150, -84, -28, 28, 84, 150].map((bend): CoverShape => ({ d: `M196 94 Q${196 + bend} 190 196 286`, stroke: "paper", width: 4 })),
    ...[[44, 170, 18], [66, 262, 11], [274, 62, 14]].map(([x, y, r]): CoverShape => ({ d: polygon(x!, y!, r!, 4, 0, r! * 0.22), fill: "accent" })),
  ],
  flower: () => [
    ...times(10, (n): CoverShape => { const angle = (n * Math.PI) / 5; return { d: `M205 205 Q${at(205, 205, 96, angle - 0.42)} ${at(205, 205, 138, angle)} Q${at(205, 205, 96, angle + 0.42)} 205 205Z`, fill: "accent", opacity: n % 2 ? 0.55 : 1 }; }),
    { cx: 205, cy: 205, r: 30, fill: "paper" }, { cx: 205, cy: 205, r: 17, fill: "accent" },
  ],
  leaves: () => [[36, 306, -1.25, 170], [112, 316, -1.5, 190], [196, 318, -1.75, 176], [268, 312, -1.95, 214], [300, 250, -2.5, 150]].flatMap(([x, y, angle, length], n): CoverShape[] => [
    { d: `M${x} ${y} Q${at(x!, y!, length! * 0.55, angle! - 0.5)} ${at(x!, y!, length!, angle!)} Q${at(x!, y!, length! * 0.55, angle! + 0.5)} ${x} ${y}Z`, fill: "accent", opacity: n % 2 ? 0.6 : 1 },
    { d: `M${x} ${y} L${at(x!, y!, length! * 0.86, angle!)}`, stroke: "paper", width: 3 },
  ]),
  hearts: () => [[206, 208, 62], [80, 250, 30], [268, 96, 22], [130, 164, 16], [30, 180, 13], [146, 286, 13]].map(([x, y, size], n): CoverShape => ({ d: heart(x!, y!, size!), fill: "accent", opacity: n % 2 ? 0.65 : 1 })),
  bolt: () => [[60, 0, 1], [-74, 64, 0.62], [186, 120, 0.5]].map(([x, y, size], n): CoverShape => ({
    d: `M${x! + 170 * size!} ${y! + 70 * size!} L${x! + 92 * size!} ${y! + 196 * size!} H${x! + 146 * size!} L${x! + 112 * size!} ${y! + 298 * size!} L${x! + 222 * size!} ${y! + 158 * size!} H${x! + 164 * size!} L${x! + 208 * size!} ${y! + 70 * size!}Z`, fill: "accent", opacity: n ? 0.5 : 1 })),
  confetti: () => times(46, (n): CoverShape => {
    const x = scatter(n) * 300, y = 40 + scatter(n + 60) * 260, size = 5 + scatter(n + 120) * 9, turn = scatter(n + 180) * Math.PI;
    if (n % 3 === 0) return { cx: Math.round(x), cy: Math.round(y), r: Math.round(size * 0.7), fill: "accent", opacity: 0.8 };
    return n % 3 === 1 ? { d: `M${at(x, y, size * 1.5, turn)} L${at(x, y, size * 1.5, turn + Math.PI)}`, stroke: "accent", width: 7 } : { d: polygon(x, y, size, 3, turn), fill: "accent", opacity: 0.7 };
  }),
  clouds: () => [[176, 168, 1.15, 0.45], [24, 226, 1, 0.7], [168, 272, 1.4, 1]].map(([x, y, s, opacity]): CoverShape => ({
    d: `M${x} ${y} a${26 * s!} ${26 * s!} 0 0 1 ${22 * s!} ${-34 * s!} a${36 * s!} ${36 * s!} 0 0 1 ${66 * s!} ${-6 * s!} a${25 * s!} ${25 * s!} 0 0 1 ${24 * s!} ${40 * s!}Z`, fill: "accent", opacity })),
  blobs: () => [
    { d: "M170 130 C230 84 330 120 318 206 C308 284 244 322 184 290 C128 260 112 176 170 130Z", fill: "accent" },
    { d: "M-20 214 C20 168 92 190 98 246 C104 304 34 340 -14 314Z", fill: "accent", opacity: 0.6 },
    { d: "M196 176 C232 152 278 178 270 218 C262 258 214 262 194 236 C178 214 176 190 196 176Z", fill: "paper" }, { cx: 130, cy: 112, r: 17, fill: "accent", opacity: 0.75 },
  ],
  ripples: () => [[70, 262], [242, 168]].flatMap(([cx, cy], group) => times(6, (n): CoverShape => ({ cx: cx!, cy: cy!, r: 12 + n * 23, stroke: "accent", width: 7 - n * 0.8, opacity: (group ? 1 : 0.7) - n * 0.08 }))),
  weave: () => times(30, (n): CoverShape => {
    const row = Math.floor(n / 5), x = (n % 5) * 62 + 4, y = row * 52 + 6;
    return { d: (n % 5 + row) % 2 ? times(3, (k) => `M${x} ${y + 8 + k * 15} h52`).join(" ") : times(3, (k) => `M${x + 11 + k * 15} ${y} v46`).join(" "), stroke: "accent", width: 7 };
  }),
};

export function coverShapes(pattern: string): CoverShape[] {
  return (SHAPES[pattern as CoverPattern] ?? SHAPES.rings)();
}

/** How strongly the pattern shows; the title always sits on top of it. */
export const COVER_PATTERN_OPACITY = 0.6;

/** Title size as a share of the cover's width, so long words and many lines still fit. */
export function coverTitleScale(title: string) {
  const words = title.split(/\s+/);
  const lines = title.split("\n");
  // A line may wrap between words, so only the longest word limits the width.
  const longest = Math.max(1, ...words.map((word) => word.length));
  const size = (scale: number) => {
    const perLine = Math.max(1, Math.floor(0.82 / (scale * 0.7)));
    const rows = lines.reduce((sum, line) => {
      let count = 1, width = 0;
      for (const word of line.split(" ")) {
        if (width && width + 1 + word.length > perLine) { count++; width = word.length; } else width += (width ? 1 : 0) + word.length;
      }
      return sum + count;
    }, 0);
    return rows * scale <= 0.64;
  };
  let scale = Math.min(0.2, 0.82 / (longest * 0.7));
  while (scale > 0.07 && !size(scale)) scale -= 0.005;
  return Math.max(0.07, scale);
}

export type StationKind = "station" | "mixtape" | "chart";
export type Station = {
  id: string; kind: StationKind; title: string; subtitle: string; description: string; category: string; cover: Cover;
  /** Songs you can play; null for a live chart in a listing. */ total: number | null;
  saved: boolean; savedAt: string | null;
  /** The first song's cover. */ artworkUrl?: string | null;
  /** Place among the stations that fit this listener; the lowest comes first. Older servers leave it out. */ forYou?: number | null;
};
export type StationSong = {
  title: string; artist: string; album: string | null; artworkUrl: string | null; durationSec: number | null;
  artistIds: string[]; videoId: string | null; importable: boolean;
  /** Mint is still looking this song up. */ pending?: boolean; explicit?: boolean;
  library: { trackId: string; stage: string; progress: number } | null;
  context: { query: string | null } | { chartId: string } | { artistId: string };
};
export type StationDetail = Station & { total: number; durationSec: number; waiting: number; songs: StationSong[] };

const KINDS: Record<StationKind, string> = { station: "Station", mixtape: "Mixtape", chart: "Chart" };
export const stationKind = (station: Pick<Station, "kind">) => KINDS[station.kind] ?? "Station";
export const stationLine = (station: Pick<Station, "kind" | "subtitle" | "total">) =>
  station.subtitle || (station.total ? `${station.total} songs` : stationKind(station));

/** A browse tile in the cover's two colours, deep enough for white text on every one. */
export function tileColors({ paper, accent }: Pick<Cover, "paper" | "accent">): [string, string] {
  return [deepen(accent), deepen(paper)];
}

function deepen(hex: string) {
  const [r, g, b] = [1, 3, 5].map((at) => parseInt(hex.slice(at, at + 2), 16) / 255) as [number, number, number];
  const max = Math.max(r, g, b), min = Math.min(r, g, b), range = max - min;
  if (range < 0.06) return "#5b6472";
  const hue = (max === r ? ((g - b) / range + 6) % 6 : max === g ? (b - r) / range + 2 : (r - g) / range + 4) * 60;
  let light = Math.max((max + min) / 2, 0.36), color = [r, g, b];
  // White needs a contrast of 3.2 for text this large.
  for (; light > 0.2; light -= 0.02) {
    const chroma = (1 - Math.abs(2 * light - 1)) * 0.72;
    color = [0, 8, 4].map((n) => { const k = (n + hue / 30) % 12; return light - chroma / 2 * Math.max(-1, Math.min(k - 3, 9 - k, 1)); });
    const luminance = color.reduce((sum, value, i) => sum + [0.2126, 0.7152, 0.0722][i]! * (value <= 0.04 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4), 0);
    if (1.05 / (luminance + 0.05) >= 3.2) break;
  }
  return `#${color.map((value) => Math.round(value * 255).toString(16).padStart(2, "0")).join("")}`;
}

/** Stations in shelves, in the order the administrator arranged them. */
export function stationShelves(stations: readonly Station[]) {
  const shelves = new Map<string, Station[]>();
  for (const station of stations) shelves.set(station.category, [...(shelves.get(station.category) ?? []), station]);
  return [...shelves].map(([title, items]) => ({ title, stations: items }));
}

/** Stations and charts look their songs up in the catalog: without one only those somebody kept stay. */
export const stationsHere = <T extends Pick<Station, "kind" | "saved">>(stations: readonly T[], catalog: string | null) =>
  catalog ? [...stations] : stations.filter(({ kind, saved }) => saved && kind !== "chart");

/** Home's shelf: the stations that fit the listener, then the administrator's order, which keeps new ones in sight. */
export const homeStations = (stations: readonly Station[]) => [
  ...stations.filter((station) => station.forYou != null).sort((a, b) => a.forYou! - b.forYou!),
  ...stations.filter((station) => station.forYou == null),
].slice(0, 14);

/** Puts a station someone just opened first, as the server will. */
export const openedStation = (stations: readonly Station[], id: string) => {
  const first = Math.min(0, ...stations.map((station) => station.forYou ?? 0)) - 1;
  return stations.map((station) => station.id === id ? { ...station, forYou: first } : station);
};

export const stationsPath = "/api/music/stations";
export const stationPath = (id: string) => `${stationsPath}/${encodeURIComponent(id)}`;

/** Where the server re-reads a song before adding it. */
export function stationContext(song: StationSong): { query: string } | { chartId: string } | { artistId: string } {
  return "query" in song.context ? { query: song.context.query || `${song.title} ${song.artist}`.slice(0, 100) } : song.context;
}
