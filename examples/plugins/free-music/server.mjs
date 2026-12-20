// A Mint plugin: albums that artists gave away under a Creative Commons license, from the Internet Archive.
// Run it with Node 22 and nothing else: `node server.mjs`, then add http://127.0.0.1:7171/manifest.json in Mint.
// docs/plugins.md explains every answer.
import { createServer } from "node:http";

const PORT = Number(process.env.PORT ?? 7171), HOST = process.env.HOST ?? "127.0.0.1";
const archive = "https://archive.org", pages = 30;
/** Only what its license lets people copy. */
const free = "mediatype:audio AND collection:netlabels AND licenseurl:*creativecommons*";

const shelves = {
  loved: { name: "Free and loved", query: free, sort: "downloads desc" },
  electronic: { name: "Free electronic", query: `${free} AND subject:electronic`, sort: "downloads desc" },
  ambient: { name: "Free ambient", query: `${free} AND subject:ambient`, sort: "downloads desc" },
  guitar: { name: "Free indie and rock", query: `${free} AND subject:(indie OR rock)`, sort: "downloads desc" },
};

const manifest = {
  id: "org.archive.netlabels", version: "1.0.0", name: "Netlabels",
  description: "Albums that artists and small labels gave away under a Creative Commons license, from the Internet Archive.",
  logo: `${archive}/services/img/netlabels`,
  resources: ["catalog", "meta", "stream"],
  catalogs: Object.entries(shelves).map(([id, { name }], at) => ({ type: "album", id, name, ...(at ? {} : { extra: [{ name: "search" }] }) })),
};

const first = (value) => Array.isArray(value) ? value[0] : value;
const cover = (id) => `${archive}/services/img/${encodeURIComponent(id)}`;

async function read(path) {
  const response = await fetch(archive + path, { signal: AbortSignal.timeout(12_000), headers: { "user-agent": "Mint free-music plugin" } });
  if (!response.ok) throw new Error(`The archive answered with ${response.status}`);
  return response.json();
}

async function catalog(id, search) {
  const shelf = shelves[id];
  if (!shelf) return null;
  // Only words: the archive's own search language stays out of it.
  const words = search?.replace(/[^\p{L}\p{N} ]/gu, " ").trim();
  const query = new URLSearchParams({ q: words ? `${free} AND (title:(${words}) OR creator:(${words}))` : shelf.query, rows: String(pages), output: "json", "sort[]": shelf.sort });
  for (const field of ["identifier", "title", "creator", "year"]) query.append("fl[]", field);
  const { response } = await read(`/advancedsearch.php?${query}`);
  return { metas: response.docs.map((album) => ({ id: album.identifier, type: "album", name: first(album.title), artist: first(album.creator), year: first(album.year), poster: cover(album.identifier) })) };
}

/** What Mint compares with other sources. */
function quality(file) {
  const bytes = Number(file.size) || undefined, length = seconds(file.length);
  return { codec: "mp3", bytes, bitrate: bytes && length ? Math.round(bytes / 125 / length) : undefined };
}

/** `4:05`, `245.3` or `1:02:03` in seconds. */
const seconds = (length) => String(length ?? "").split(":").reduce((sum, part) => sum * 60 + Number(part), 0) || undefined;

async function meta(id) {
  const { metadata, files } = await read(`/metadata/${encodeURIComponent(id)}`);
  if (!metadata) return null;
  // The same song comes in several sizes; the variable one sounds best for its size.
  const best = ["VBR MP3", "320Kbps MP3", "256Kbps MP3", "192Kbps MP3", "128Kbps MP3"].map((format) => files.filter((file) => file.format === format)).find((list) => list.length) ?? [];
  const track = (file) => parseInt(file.track, 10) || 999;
  best.sort((a, b) => track(a) - track(b) || a.name.localeCompare(b.name));
  return { meta: { id, type: "album", name: first(metadata.title), artist: first(metadata.creator), year: first(metadata.year ?? metadata.date)?.slice(0, 4), poster: cover(id),
    songs: best.map((file) => ({ id: `${id}/${file.name}`, type: "song", name: file.title ?? file.name.replace(/\.\w+$/, ""), artist: file.artist ?? first(metadata.creator), duration: seconds(file.length), quality: quality(file) })) } };
}

/** A song's id is the file's place in the archive. */
const stream = (id) => ({ streams: [{ url: `${archive}/download/${id.split("/").map(encodeURIComponent).join("/")}` }] });

async function answer(path) {
  if (path === "/manifest.json") return manifest;
  const [resource, , id] = path.replace(/^\/|\.json$/g, "").split("/").map(decodeURIComponent);
  if (resource === "catalog") return catalog(id, new URLSearchParams(path.split("/")[4]?.replace(/\.json$/, "")).get("search"));
  if (resource === "meta") return meta(id);
  return resource === "stream" ? stream(id) : null;
}

createServer(async (request, response) => {
  const send = (status, body) => response.writeHead(status, { "content-type": "application/json", "access-control-allow-origin": "*" }).end(JSON.stringify(body));
  try {
    const body = await answer(new URL(request.url, "http://plugin").pathname);
    send(body ? 200 : 404, body ?? { error: "Not here" });
  } catch (failure) {
    console.error(failure.message);
    send(502, { error: "The Internet Archive didn’t answer" });
  }
}).listen(PORT, HOST, () => console.log(`Add this in Mint: http://${HOST}:${PORT}/manifest.json`));
