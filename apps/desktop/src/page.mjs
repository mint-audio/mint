// Serves the app's own page, and the songs and covers kept on this computer, under mint-app://app/.
import { createReadStream } from "node:fs";
import { stat } from "node:fs/promises";
import { extname, join, sep } from "node:path";
import { Readable } from "node:stream";

export const SCHEME = "mint-app", HOST = "app", KEPT = "/kept/";
const TYPES = { ".html": "text/html; charset=utf-8", ".js": "text/javascript", ".css": "text/css", ".json": "application/json", ".png": "image/png", ".jpg": "image/jpeg", ".svg": "image/svg+xml",
  ".ico": "image/x-icon", ".ttf": "font/ttf", ".otf": "font/otf", ".woff2": "font/woff2", ".wasm": "application/wasm", ".mp3": "audio/mpeg" };
/** Only our own scripts run. Pictures, sound and data come from the listener's server, whichever that is. */
export const POLICY = ["default-src 'none'", "script-src 'self' 'wasm-unsafe-eval'", "style-src 'self' 'unsafe-inline'", "font-src 'self' data:", "worker-src 'self' blob:",
  "img-src 'self' data: blob: https: http://localhost:* http://127.0.0.1:*", "media-src 'self' data: blob: https: http://localhost:* http://127.0.0.1:*",
  "connect-src 'self' data: blob: https: wss: http://localhost:* http://127.0.0.1:* ws://localhost:* ws://127.0.0.1:*", "base-uri 'none'", "form-action 'none'"].join("; ");

/** The file a path names inside `folder`, or nothing when it points anywhere else. */
export function inside(folder, path) {
  let name;
  try { name = decodeURIComponent(path); } catch { return; }
  if (/[\0\\:]/.test(name)) return;
  const file = join(folder, name);
  return file === folder || file.startsWith(folder.endsWith(sep) ? folder : folder + sep) ? file : undefined;
}

/** The bytes a Range header asks for: undefined for all, null when there are none. */
export function range(header, size) {
  const found = /^bytes=(\d*)-(\d*)$/.exec(header ?? "");
  if (!found || (!found[1] && !found[2])) return undefined;
  const start = found[1] ? Number(found[1]) : Math.max(0, size - Number(found[2]));
  const end = found[1] && found[2] ? Math.min(Number(found[2]), size - 1) : size - 1;
  return start <= end && start < size ? { start, end } : null;
}

export function serve(page, kept) {
  return async request => {
    const { pathname, host } = new URL(request.url);
    const mine = pathname.startsWith(KEPT);
    const file = host === HOST && (mine ? inside(kept, pathname.slice(KEPT.length)) : inside(page, pathname === "/" ? "/index.html" : pathname));
    const info = file && await stat(file).catch(() => null);
    if (!info?.isFile()) return new Response("Not found", { status: 404 });
    const headers = { "Accept-Ranges": "bytes", "Content-Type": TYPES[extname(file)] ?? "application/octet-stream", "X-Content-Type-Options": mine ? "" : "nosniff" };
    if (!mine) { headers["Content-Security-Policy"] = POLICY; headers["Cache-Control"] = "no-cache"; }
    else delete headers["X-Content-Type-Options"];
    const part = range(request.headers.get("range"), info.size);
    if (part === null) return new Response(null, { status: 416, headers: { "Content-Range": `bytes */${info.size}` } });
    if (part) headers["Content-Range"] = `bytes ${part.start}-${part.end}/${info.size}`;
    headers["Content-Length"] = String(part ? part.end - part.start + 1 : info.size);
    return new Response(info.size ? Readable.toWeb(createReadStream(file, part)) : null, { status: part ? 206 : 200, headers });
  };
}
