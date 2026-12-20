// A plugin's page for voices (`player.host.voices`): a hidden, sealed frame that turns lines into sound on this computer.
// It can't reach anything but its own files; what it needs from its one other address is fetched here and kept in the
// browser. packages/client/src/voice-kit.ts is the other side.
import { featureOpenPath, readOpen, type FeatureHost } from "@mint/client/features";
import { VOICE_PAGE, type VoiceMessage, type VoiceSound } from "@mint/client/voice-kit";
import { featureRequest } from "@/browser/features/api";

const KEPT = "mint-voices";
/** Where these files were kept while the DJ's voice was a part of Mint, so nobody downloads them twice. */
const BEFORE = ["transformers-cache", "kokoro-voices"];
const FIRST = 30 * 60_000, LINE = 180_000;

/** The address, if it is below the one that the plugin named. */
export function allowedFile(address: unknown, from: string): string | null {
  try {
    const url = new URL(String(address));
    return url.protocol === "https:" && !url.username && !url.search && !url.hash && url.href.startsWith(from) && !/%2e|%2f|%5c/i.test(url.href) ? url.href : null;
  } catch { return null; }
}

async function kept(address: string) {
  try {
    for (const name of [KEPT, ...BEFORE]) {
      const found = await caches.has(name) && await (await caches.open(name)).match(address);
      if (found) return found;
    }
  } catch { /* nothing is kept here */ }
  return undefined;
}
async function fetchFile(address: string): Promise<ArrayBuffer> {
  const known = await kept(address);
  if (known) return known.arrayBuffer();
  const response = await fetch(address, { credentials: "omit", referrerPolicy: "no-referrer" });
  if (!response.ok) throw new Error("This file couldn’t be loaded.");
  const copy = response.clone();
  void caches.open(KEPT).then((cache) => cache.put(address, copy)).catch(() => undefined);
  return response.arrayBuffer();
}

export class VoiceFrame {
  state: "idle" | "loading" | "ready" | "failed" = "idle";
  private port?: MessagePort;
  private frame?: HTMLIFrameElement;
  private count = 0;
  private waiting = new Map<number, { resolve(value: unknown): void; reject(error: Error): void }>();
  constructor(private readonly host: FeatureHost) {}

  /** Opens the frame and has it get ready, which downloads a model the first time. */
  async load() {
    if (this.state === "loading" || this.state === "ready" || !this.host.voices) return;
    this.state = "loading";
    try {
      const open = readOpen(this.host.feature, await featureRequest(featureOpenPath(this.host.feature)));
      if (!open) throw new Error("No such page.");
      await this.meet(open.files + this.host.voices.page);
      await this.ask({ ask: "load" }, FIRST);
      this.state = "ready";
    } catch { this.end(); this.state = "failed"; }
  }
  private meet(src: string) {
    return new Promise<void>((resolve, reject) => {
      const frame = this.frame = document.createElement("iframe");
      frame.hidden = true; frame.title = `${this.host.name} voice`; frame.tabIndex = -1; frame.referrerPolicy = "no-referrer";
      frame.setAttribute("sandbox", "allow-scripts"); frame.setAttribute("aria-hidden", "true");
      frame.onload = () => {
        const { port1, port2 } = new MessageChannel();
        this.port = port1;
        port1.onmessage = ({ data }: MessageEvent<VoiceMessage | null>) => void this.hear(data);
        frame.contentWindow!.postMessage({ mintVoice: VOICE_PAGE }, "*", [port2]);
        resolve();
      };
      frame.onerror = () => reject(new Error("The page didn’t open."));
      frame.src = src;
      document.body.append(frame);
    });
  }
  private async hear(data: VoiceMessage | null) {
    if (!data || typeof data.n !== "number") return;
    const { port } = this, { n } = data;
    if (data.ask === undefined) {
      const wait = this.waiting.get(n);
      this.waiting.delete(n);
      if (data.error === undefined) wait?.resolve(data.is); else wait?.reject(new Error(String(data.error)));
    } else if (data.ask === "file") {
      const address = allowedFile(data.address, this.host.voices!.from);
      try {
        if (!address) throw new Error("This address isn’t one of the plugin’s.");
        const file = await fetchFile(address);
        port?.postMessage({ n, is: file } satisfies VoiceMessage, [file]);
      } catch (error) { port?.postMessage({ n, error: error instanceof Error ? error.message : "This file couldn’t be loaded." } satisfies VoiceMessage); }
    }
  }
  private ask(what: Omit<VoiceMessage, "n">, most: number) {
    return new Promise<unknown>((resolve, reject) => {
      const n = ++this.count, timer = setTimeout(() => { this.waiting.delete(n); reject(new Error("The voice took too long.")); }, most);
      this.waiting.set(n, { resolve: (value) => { clearTimeout(timer); resolve(value); }, reject: (error) => { clearTimeout(timer); reject(error); } });
      if (this.port) this.port.postMessage({ n, ...what } satisfies VoiceMessage); else this.waiting.get(n)!.reject(new Error("The page is gone."));
    });
  }
  async say(text: string, voice: string): Promise<VoiceSound> {
    const sound = await this.ask({ ask: "say", text, voice }, LINE) as Partial<VoiceSound> | null;
    if (!(sound?.samples instanceof Float32Array) || !sound.samples.length || typeof sound.rate !== "number" || !(sound.rate >= 8000 && sound.rate <= 96_000)) throw new Error("This is no sound.");
    return sound as VoiceSound;
  }
  end() {
    for (const { reject } of [...this.waiting.values()]) reject(new Error("The page is gone."));
    this.waiting.clear(); this.port?.close(); this.port = undefined; this.frame?.remove(); this.frame = undefined; this.state = "idle";
  }
}
