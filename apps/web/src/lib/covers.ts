import { useCallback, useEffect, useState } from "react";
import { coverInks, type Theme } from "@mint/client/theme";
import { pictureAgain, pictureUrl } from "@mint/client/picture";
import { useTheme } from "./theme";

/** How many pixels wide a redrawn cover is. */
const WIDTH = { pixel: 32, dither: 64, tone: 320 } as const;
const BAYER = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
const parts = (color: string) => [1, 3, 5].map((at) => parseInt(color.slice(at, at + 2), 16));

const palette = (theme: Theme) => coverInks(theme).map(parts);

/** A cover is a square. A picture that is clearly wider or higher keeps its shape, with twice as many pixels on its short
 * side: it is a scene that is shown large, and would be nothing but squares otherwise. */
export function redrawnSize(wide: number, high: number, size: number): [number, number] {
  const ratio = wide / high;
  if (ratio <= 1.2 && ratio >= 1 / 1.2) return [size, size];
  const short = size * 2, long = Math.round(short * Math.min(3, Math.max(ratio, 1 / ratio)));
  return ratio > 1 ? [long, short] : [short, long];
}

function redraw(image: HTMLImageElement, mode: keyof typeof WIDTH, theme: Theme): string | null {
  const size = WIDTH[mode], canvas = document.createElement("canvas"), { naturalWidth: wide, naturalHeight: high } = image;
  if (!wide || !high) return null;
  const [width, height] = redrawnSize(wide, high, size), side = Math.min(wide / width, high / height);
  canvas.width = width; canvas.height = height;
  const pen = canvas.getContext("2d", { willReadFrequently: true })!;
  pen.imageSmoothingQuality = "high";
  pen.drawImage(image, (wide - side * width) / 2, (high - side * height) / 2, side * width, side * height, 0, 0, width, height);
  const picture = pen.getImageData(0, 0, width, height), { data } = picture;
  if (mode === "pixel") {
    // Fewer shades and a little more colour, as if someone had painted it by hand.
    for (let at = 0; at < data.length; at += 4) {
      const gray = data[at]! * 0.3 + data[at + 1]! * 0.59 + data[at + 2]! * 0.11;
      for (let part = 0; part < 3; part++) data[at + part] = Math.round((gray + (data[at + part]! - gray) * 1.3) / 20) * 20;
    }
  } else {
    // Plain numbers in one piece: a page has dozens of covers, and nothing else happens while one is drawn.
    const light = new Float32Array(width * height);
    for (let at = 0; at < light.length; at++) light[at] = data[at * 4]! * 0.3 + data[at * 4 + 1]! * 0.59 + data[at * 4 + 2]! * 0.11;
    // Stretch from the darkest to the lightest, or a dim cover becomes a black square.
    const sorted = light.slice().sort(), low = sorted[Math.floor(sorted.length * 0.03)]!, high = sorted[Math.floor(sorted.length * 0.97)]!;
    const inks = palette(theme), steps = inks.length - 1;
    for (let at = 0; at < light.length; at++) {
      const level = Math.max(0, Math.min(1, (light[at]! - low) / Math.max(24, high - low))) * steps;
      const base = Math.min(steps - 1, Math.floor(level)), rest = level - base;
      const share = mode === "tone" ? rest : rest > (BAYER[(Math.floor(at / width) % 4) * 4 + at % width % 4]! + 0.5) / 16 ? 1 : 0;
      for (let part = 0; part < 3; part++) data[at * 4 + part] = inks[base]![part]! + (inks[base + 1]![part]! - inks[base]![part]!) * share;
    }
  }
  pen.putImageData(picture, 0, 0);
  return mode === "tone" ? canvas.toDataURL("image/webp", 0.86) : canvas.toDataURL("image/png");
}

/** Covers are drawn one at a time with a moment in between, so that a page full of them still loads and reacts. The
 * ones that are shown large go first. */
const waiting: (() => void)[] = [];
let drawing = false;
function drawNext() {
  const draw = waiting.shift();
  drawing = !!draw;
  if (draw) setTimeout(() => { try { draw(); } finally { drawNext(); } });
}
function inTurn(draw: () => void, first: boolean) {
  if (first) waiting.unshift(draw); else waiting.push(draw);
  if (!drawing) drawNext();
}

const drawn = new Map<string, Promise<string | null>>();
const coverKey = (src: string, theme: Theme) => { const mode = theme.layout.covers; return mode === "usual" ? null : `${mode}|${mode === "pixel" ? "" : palette(theme).join()}|${src}`; };
/** A cover drawn for a theme; null when it is shown as it is. */
export function drawnCover(src: string, theme: Theme, first = false): Promise<string | null> {
  const mode = theme.layout.covers, key = coverKey(src, theme);
  if (!key || mode === "usual") return Promise.resolve(null);
  let work = drawn.get(key);
  if (!work) {
    work = new Promise((resolve) => {
      const image = new Image();
      // A picture that didn't come may come later, and is then drawn.
      image.onerror = () => { drawn.delete(key); resolve(null); };
      image.onload = () => inTurn(() => { try { resolve(redraw(image, mode, theme)); } catch { resolve(null); } }, first);
      image.src = pictureUrl(src);
    });
    if (drawn.size > 400) drawn.delete(drawn.keys().next().value!);
    drawn.set(key, work);
  }
  return work;
}
/** The cover as the theme shows it: as it is, in big pixels, or in the theme's own colours. Null while it is being drawn. */
export function useCover(src: string | null, first = false): string | null {
  const { theme } = useTheme();
  const key = src ? coverKey(src, theme) : null;
  const [done, setDone] = useState<{ key: string; url: string } | null>(null);
  useEffect(() => {
    if (!key || !src) return;
    let current = true;
    const work = drawnCover(src, theme, first);
    // A picture from a place that doesn't let Mint read it is shown as it is.
    void work.then((url) => { if (current) setDone({ key, url: url ?? pictureUrl(src) }); });
    return () => { current = false; };
  // The key says everything that matters about the theme.
  }, [key]);
  return !src ? null : !key ? pictureUrl(src) : done?.key === key ? done.url : null;
}

/** Whether a picture is missing now, and what to call when it fails. One that may come later is asked for again a few times. */
export function usePictureTries(src?: string | null) {
  const [missing, setMissing] = useState<{ src: string; failures: number; waiting: boolean } | null>(null);
  const mine = missing && missing.src === src ? missing : null;
  useEffect(() => {
    const wait = mine?.waiting ? pictureAgain(mine.src, mine.failures) : null;
    if (wait === null) return;
    const timer = window.setTimeout(() => setMissing((old) => old && { ...old, waiting: false }), wait);
    return () => window.clearTimeout(timer);
  }, [mine]);
  const failed = useCallback(() => {
    if (src) setMissing((old) => ({ src, failures: old?.src === src ? old.failures + 1 : 1, waiting: true }));
  }, [src]);
  return { missing: !!mine?.waiting, failed };
}
