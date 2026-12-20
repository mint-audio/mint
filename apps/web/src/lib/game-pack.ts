import { useSyncExternalStore } from "react";

/**
 * A resource pack, or the game itself, that someone picked from their own computer for the Blocks theme. Only the
 * pictures the theme uses are read, and they are kept in this browser: Mint never sends them anywhere.
 */
const ROOT = "assets/minecraft/textures/";
const PICTURES: Record<string, string> = {
  button: "gui/sprites/widget/button", "button-on": "gui/sprites/widget/button_highlighted", field: "gui/sprites/widget/text_field", slot: "gui/sprites/container/slot",
  panel: "gui/container/generic_54", hotbar: "gui/sprites/hud/hotbar", selected: "gui/sprites/hud/hotbar_selection", "xp-empty": "gui/sprites/hud/experience_bar_background", xp: "gui/sprites/hud/experience_bar_progress",
  "heart-empty": "gui/sprites/hud/heart/container", heart: "gui/sprites/hud/heart/full", title: "gui/title/minecraft", handle: "gui/sprites/widget/slider_handle",
  front: "gui/title/background/panorama_0", right: "gui/title/background/panorama_1", back: "gui/title/background/panorama_2", left: "gui/title/background/panorama_3",
  search: "item/compass_16", settings: "item/diamond_sword", admin: "item/nether_star",
  "grass-top": "block/grass_block_top", "grass-side": "block/grass_block_side", "grass-over": "block/grass_block_side_overlay", "juke-top": "block/jukebox_top", "juke-side": "block/jukebox_side", chest: "entity/chest/normal",
};

/** The named entries of a zip file. The browser itself does the unpacking. */
export async function readZip(file: Blob, names: ReadonlySet<string>): Promise<Map<string, Blob>> {
  const broken = new Error("That isn’t a resource pack or a game file.");
  const view = async (from: number, to: number) => new DataView(await file.slice(from, to).arrayBuffer());
  const tailAt = Math.max(0, file.size - 65_557), tail = await view(tailAt, file.size);
  let end = tail.byteLength - 22;
  while (end >= 0 && tail.getUint32(end, true) !== 0x06054b50) end--;
  if (end < 0) throw broken;
  const size = tail.getUint32(end + 12, true), start = tail.getUint32(end + 16, true);
  if (start + size > file.size || size > 32 * 1024 * 1024) throw broken;
  const list = await view(start, start + size), text = new TextDecoder(), found = new Map<string, Blob>();
  for (let at = 0; at + 46 <= list.byteLength && list.getUint32(at, true) === 0x02014b50;) {
    const [method, packed, full, nameSize, extra, comment, offset] = [list.getUint16(at + 10, true), list.getUint32(at + 20, true), list.getUint32(at + 24, true), list.getUint16(at + 28, true), list.getUint16(at + 30, true), list.getUint16(at + 32, true), list.getUint32(at + 42, true)];
    const name = text.decode(new Uint8Array(list.buffer, at + 46, nameSize));
    at += 46 + nameSize + extra + comment;
    if (!names.has(name) || full > 16 * 1024 * 1024 || (method !== 0 && method !== 8)) continue;
    const head = await view(offset, offset + 30), from = offset + 30 + head.getUint16(26, true) + head.getUint16(28, true);
    const data = file.slice(from, from + packed);
    found.set(name, method ? await new Response(data.stream().pipeThrough(new DecompressionStream("deflate-raw"))).blob() : data);
  }
  return found;
}

/** `server` is the pack's tag when it came from this Mint rather than from a file someone picked. */
type Pack = { name: string; pictures: Record<string, Blob>; server?: string };
const store = <T,>(mode: IDBTransactionMode, work: (store: IDBObjectStore) => IDBRequest<T>) => new Promise<T>((resolve, reject) => {
  const open = indexedDB.open("mint-look", 1);
  open.onupgradeneeded = () => open.result.createObjectStore("packs");
  open.onerror = () => reject(open.error);
  open.onsuccess = () => { const request = work(open.result.transaction("packs", mode).objectStore("packs")); request.onsuccess = () => { resolve(request.result); open.result.close(); }; request.onerror = () => { reject(request.error); open.result.close(); }; };
});

const listeners = new Set<() => void>();
let worn: string | null = null, urls: string[] = [];
export const useGamePack = () => useSyncExternalStore((listener) => { listeners.add(listener); return () => { listeners.delete(listener); }; }, () => worn, () => null);

const canvas = (size: number) => { const made = document.createElement("canvas"); made.width = made.height = size; const pen = made.getContext("2d", { willReadFrequently: true })!; pen.imageSmoothingEnabled = false; return { made, pen }; };
/** A block the way it looks in the hand: its top and two of its sides. */
function cube(top: CanvasImageSource, side: CanvasImageSource, size = 96): HTMLCanvasElement {
  const { made, pen } = canvas(size), half = size / 2, low = size / 4, tall = size * 0.5;
  const face = (picture: CanvasImageSource, a: number, b: number, c: number, d: number, x: number, y: number, dark: number) => {
    pen.setTransform(a / 16, b / 16, c / 16, d / 16, x, y); pen.drawImage(picture, 0, 0, 16, 16);
    pen.fillStyle = `rgb(0 0 0 / ${dark})`; pen.fillRect(0, 0, 16, 16);
  };
  face(top, half, low, -half, low, half, 0, 0);
  face(side, half, low, 0, tall, 0, low, 0.2);
  face(side, half, -low, 0, tall, half, low * 2, 0.4);
  return made;
}
const part = (draw: (pen: CanvasRenderingContext2D) => void) => { const { made, pen } = canvas(16); draw(pen); return made; };

async function paint(pack: Pack | null) {
  const { style, dataset } = document.documentElement;
  urls.forEach((url) => URL.revokeObjectURL(url)); urls = [];
  const set = (name: string, blob: Blob | null) => { if (!blob) return; const url = URL.createObjectURL(blob); urls.push(url); style.setProperty(`--game-${name}`, `url("${url}")`); };
  for (const name of [...Object.keys(PICTURES), "home", "mix", "library"]) style.removeProperty(`--game-${name}`);
  if (pack) {
    const { pictures } = pack;
    for (const [name, blob] of Object.entries(pictures)) set(name, blob);
    const image = (name: string) => pictures[name] ? createImageBitmap(pictures[name]) : null;
    const blob = (from: HTMLCanvasElement) => new Promise<Blob | null>((resolve) => from.toBlob(resolve));
    const [grassTop, grassSide, grassOver, jukeTop, jukeSide, chest] = await Promise.all(["grass-top", "grass-side", "grass-over", "juke-top", "juke-side", "chest"].map(image));
    // Grass comes gray and is coloured by where it grows.
    const tinted = (picture: ImageBitmap) => part((pen) => { pen.drawImage(picture, 0, 0, 16, 16, 0, 0, 16, 16); pen.globalCompositeOperation = "multiply"; pen.fillStyle = "#91bd59"; pen.fillRect(0, 0, 16, 16); pen.globalCompositeOperation = "destination-in"; pen.drawImage(picture, 0, 0, 16, 16, 0, 0, 16, 16); });
    if (grassTop && grassSide) set("home", await blob(cube(tinted(grassTop), part((pen) => { pen.drawImage(grassSide, 0, 0, 16, 16); if (grassOver) pen.drawImage(tinted(grassOver), 0, 0); }))));
    if (jukeTop && jukeSide) set("mix", await blob(cube(jukeTop, jukeSide)));
    if (chest) {
      const unit = chest.width / 64, cut = (pen: CanvasRenderingContext2D, x: number, y: number, w: number, h: number, ...to: [number, number, number, number]) => pen.drawImage(chest, x * unit, y * unit, w * unit, h * unit, ...to);
      const lid = part((pen) => cut(pen, 28, 0, 14, 14, 0, 0, 16, 16));
      // The sheet holds the chest upside down.
      const front = part((pen) => { pen.translate(0, 16); pen.scale(1, -1); cut(pen, 42, 14, 14, 5, 0, 10.3, 16, 5.7); cut(pen, 42, 33, 14, 10, 0, 0, 16, 11.4); cut(pen, 1, 1, 2, 4, 7, 8, 2, 4); });
      set("library", await blob(cube(lid, front)));
    }
    dataset.game = Object.keys(pictures).join(" ");
  } else delete dataset.game;
  worn = pack?.name ?? null;
  listeners.forEach((listener) => listener());
}

/** Reads the pictures out of the file and keeps them; null goes back to what this Mint has, if anything. */
export async function applyGame(file: File | null) {
  if (!file) { await store("readwrite", (packs) => packs.delete("blocks")); await paint(null); return serverPack(); }
  await keep(file, file.name);
}

async function keep(file: Blob, name: string, server?: string) {
  const found = await readZip(file, new Set(Object.values(PICTURES).map((path) => `${ROOT}${path}.png`)));
  const pictures = Object.fromEntries(Object.entries(PICTURES).flatMap(([name, path]) => {
    const blob = found.get(`${ROOT}${path}.png`);
    // The game's own file only holds stand-ins for its large pictures.
    return blob && blob.size > 75 ? [[name, new Blob([blob], { type: "image/png" })]] : [];
  }));
  if (!Object.keys(pictures).length) throw new Error("There are no textures Mint can use in that file.");
  const pack: Pack = { name, pictures, ...(server && { server }) };
  await store("readwrite", (packs) => packs.put(pack, "blocks"));
  await paint(pack);
}

let asked = false;
/** This Mint may have the textures of the game on its own computer (`game_textures` in the launcher). */
async function serverPack(known?: Pack) {
  if (asked && known) return;
  asked = true;
  const response = await fetch("/api/themes/game", { credentials: "same-origin", headers: known?.server ? { "if-none-match": known.server } : {}, signal: AbortSignal.timeout(60_000) }).catch(() => null);
  if (response?.ok) return keep(await response.blob(), "this Mint’s game textures", response.headers.get("etag") ?? "1");
  // Turned off since: only what came from here goes.
  if (response?.status === 404 && known?.server) { await store("readwrite", (packs) => packs.delete("blocks")); await paint(null); }
}

/** Once the Blocks theme is on: what this device kept from last time, or what this Mint offers. */
export async function wearGamePack() {
  if (typeof indexedDB === "undefined" || typeof document === "undefined") return;
  const pack = await store("readonly", (packs) => packs.get("blocks") as IDBRequest<Pack | undefined>).catch(() => undefined);
  if (pack && !worn) await paint(pack).catch(() => undefined);
  if (!pack || pack.server) await serverPack(pack).catch(() => undefined);
}
