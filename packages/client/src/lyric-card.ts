/** The shareable lyric picture: where everything goes. The browser paints it on a canvas and the phone with SVG. */
export const CARD = { width: 1080, height: 1350, art: { x: 88, y: 88, size: 168, radius: 20 } } as const;
const margin = 88, inner = CARD.width - margin * 2, top = 320, bottom = 1190;

export type Rgb = readonly [red: number, green: number, blue: number];
export interface CardText { text: string; x: number; y: number; size: number; weight: 500 | 800; opacity: number }
export interface LyricCard { from: string; to: string; texts: CardText[] }

/** Generous guesses for bold sans-serif: the phone can't measure text, and a guess that is too wide still fits. */
function letterWidth(letter: string) {
  if (/[ᄀ-ᇿ⺀-퟿豈-﫿＀-｠]/.test(letter) || letter.length > 1) return 1;
  if (/[\s.,:;!'’|ilIjtfr()-]/.test(letter)) return 0.38;
  if (/[mwMW@%—…]/.test(letter)) return 0.95;
  return letter !== letter.toLowerCase() ? 0.76 : 0.64;
}
const widthOf = (text: string, size: number) => Array.from(text).reduce((sum, letter) => sum + letterWidth(letter), 0) * size;

/** Breaks between words, or between letters where a language has no spaces or a word is too long. */
function wrap(text: string, size: number) {
  const lines: string[] = [];
  let line = "", split = false;
  for (const word of text.split(/\s+/).filter(Boolean)) {
    const next = line ? `${line} ${word}` : word;
    if (widthOf(next, size) <= inner) { line = next; continue; }
    if (line) lines.push(line);
    line = "";
    for (const letter of Array.from(word)) {
      if (line && widthOf(line + letter, size) > inner) { lines.push(line); line = ""; split ||= letterWidth(letter) < 1; }
      line += letter;
    }
  }
  if (line) lines.push(line);
  return { lines, split };
}

function clip(text: string, size: number, width: number) {
  if (widthOf(text, size) <= width) return text;
  const letters = Array.from(text);
  while (letters.length && widthOf(`${letters.join("")}…`, size) > width) letters.pop();
  return `${letters.join("").trimEnd()}…`;
}

function hsl(hue: number, saturation: number, light: number) {
  const channel = (n: number) => {
    const k = (n + hue / 30) % 12;
    return Math.round(255 * (light - saturation * Math.min(light, 1 - light) * Math.max(-1, Math.min(k - 3, 9 - k, 1)))).toString(16).padStart(2, "0");
  };
  return `#${channel(0)}${channel(8)}${channel(4)}`;
}

/** The cover's own colour, made strong enough to look like it and dark enough for white words. */
export function cardColors(color?: Rgb): Pick<LyricCard, "from" | "to"> {
  const [r, g, b] = (color ?? [34, 150, 120]).map((value) => value / 255) as [number, number, number];
  const max = Math.max(r, g, b), min = Math.min(r, g, b), spread = max - min;
  const hue = !spread ? 0 : 60 * (max === r ? ((g - b) / spread + 6) % 6 : max === g ? (b - r) / spread + 2 : (r - g) / spread + 4);
  const saturation = spread < 0.04 ? 0 : Math.min(0.8, Math.max(0.4, (spread / max) * 1.4));
  return { from: hsl(hue, saturation, 0.36), to: hsl((hue + 20) % 360, saturation, 0.14) };
}

/** The average colour inside a blurhash, the only colour the phone can read from a picture without new native code. */
export function blurhashColor(hash: string | null | undefined): Rgb | undefined {
  const digits = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz#$%*+,-.:;=?@[]^_{|}~";
  const part = Array.from(hash?.slice(2, 6) ?? "", (letter) => digits.indexOf(letter));
  if (part.length !== 4 || part.includes(-1)) return undefined;
  const value = part.reduce((sum, digit) => sum * 83 + digit, 0);
  return [value >> 16 & 255, value >> 8 & 255, value & 255];
}

export function lyricCard({ line, title, artist, art, color }: { line: string; title: string; artist: string; art: boolean; color?: Rgb }): LyricCard {
  const words = line.trim().slice(0, 500);
  const sizes = [120, 104, 90, 78, 66, 56, 46];
  const room = (size: number) => Math.floor((bottom - top) / (size * 1.14));
  const size = sizes.find((size) => { const { lines, split } = wrap(words, size); return !split && lines.length <= room(size); }) ?? sizes.at(-1)!;
  const all = wrap(words, size).lines, lines = all.slice(0, room(size));
  if (all.length > lines.length) lines.push(clip(`${lines.pop()}…`, size, inner));
  const step = size * 1.14, first = (top + bottom - step * lines.length) / 2 + size * 0.86;
  const x = art ? CARD.art.x + CARD.art.size + 32 : margin, width = CARD.width - margin - x;
  return { ...cardColors(color), texts: [
    { text: clip(title, 46, width), x, y: 166, size: 46, weight: 800, opacity: 1 },
    { text: clip(artist, 38, width), x, y: 220, size: 38, weight: 500, opacity: 0.8 },
    ...lines.map((text, i) => ({ text, x: margin, y: first + i * step, size, weight: 800 as const, opacity: 1 })),
    { text: "Mint", x: margin, y: CARD.height - margin, size: 44, weight: 800, opacity: 0.9 },
  ] };
}
