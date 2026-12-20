// expo-file-system for the browser: the parts Mint uses. Files live in the Windows app's folder; picked files, and
// everything in the preview, are held by the page itself.
import { desktop } from "../../src/desktop/bridge";

type Place = string | File | Directory;
const joined = (places: Place[]) => {
  const [first, ...rest] = places.map(place => typeof place === "string" ? place : place.uri);
  return [first.replace(/\/$/, ""), ...rest.map(part => encodeURIComponent(part))].join("/");
};
const plain = (base64: string) => Uint8Array.from(atob(base64), char => char.charCodeAt(0));
/** Keeps what the preview writes until the page closes. */
const held = new Map<string, Uint8Array>();
const disk = {
  exists: (uri: string) => desktop ? desktop.fileNow("exists", uri) as boolean : held.has(uri),
  read: (uri: string) => desktop ? desktop.fileNow("read", uri) as Uint8Array : held.get(uri) ?? new Uint8Array(),
  write: (uri: string, bytes: Uint8Array) => { if (desktop) desktop.fileNow("write", uri, bytes); else held.set(uri, bytes); },
  remove: (uri: string) => { if (desktop) desktop.fileNow("remove", uri); else held.delete(uri); },
};

export class File {
  uri: string;
  constructor(...places: Place[]) { this.uri = /^(blob|data):/.test(String(places[0])) ? String(places[0]) : joined(places); }
  private get picked() { return /^(blob|data):/.test(this.uri); }
  get exists() { return this.picked || disk.exists(this.uri); }
  /** A picked file's size is only known once it is read; whoever asks first has read it or takes any size. */
  get size() { return this.picked ? 0 : desktop ? desktop.fileNow("size", this.uri) as number : held.get(this.uri)?.length ?? 0; }
  create(_options?: unknown) { disk.write(this.uri, new Uint8Array()); }
  write(data: string | Uint8Array, options?: { encoding?: "base64" | "utf8" }) {
    disk.write(this.uri, typeof data !== "string" ? data : options?.encoding === "base64" ? plain(data) : new TextEncoder().encode(data));
  }
  textSync() { return new TextDecoder().decode(disk.read(this.uri)); }
  async bytes() { return this.picked ? new Uint8Array(await (await fetch(this.uri)).arrayBuffer()) : disk.read(this.uri); }
  async blob() { return this.picked ? (await fetch(this.uri)).blob() : new Blob([disk.read(this.uri) as BlobPart]); }
  delete() { if (this.picked) URL.revokeObjectURL(this.uri); else disk.remove(this.uri); }
}
/** Hands a file to the listener: Windows asks where it should go, a browser puts it with its downloads. */
export async function handOver(uri: string, name: string) {
  if (desktop && uri.startsWith(desktop.files)) return desktop.saveAs(uri, name);
  const link = document.createElement("a");
  link.href = URL.createObjectURL(await new File(uri).blob());
  link.download = name;
  link.click();
  setTimeout(() => URL.revokeObjectURL(link.href), 60_000);
  return true;
}
export class Directory {
  uri: string;
  constructor(...places: Place[]) { this.uri = joined(places); }
  get exists() { return !!desktop && desktop.fileNow("exists", this.uri) as boolean; }
  create(_options?: unknown) { desktop?.fileNow("make", this.uri); }
  delete() { disk.remove(this.uri); }
  createFile(name: string, _type?: string | null) {
    const file = new File(this, name), write = file.write.bind(file);
    // Picking a folder isn't a thing here, so each file asks for its own place.
    file.write = (data, options) => { write(data, options); void handOver(file.uri, name); };
    return file;
  }
  static async pickDirectoryAsync() { return new Directory(Paths.cache); }
}
const base = desktop?.files ?? "mint-preview:/";
export const Paths = { cache: new Directory(`${base}cache`), document: new Directory(`${base}documents`) };
