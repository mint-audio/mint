/** The kit for a plugin's page for voices (`player.host.voices` in plugin.json): a hidden, sealed frame in a browser that
 * turns a line into sound on the listener's own computer. Copy it into your plugin.
 *
 *   openVoices({
 *     load: async (file) => { model = await read(await file("https://…/model.onnx")); },
 *     say: async (text, voice) => ({ samples, rate }),
 *   });
 *
 * The frame reaches its own files only. What it needs from the address in `voices.from` it gets with `file`; Mint
 * fetches that once and keeps it in the browser. docs/feature-plugins.md, section 13. */

/** Version of what is said here. */
export const VOICE_PAGE = 1;

/** One channel, from -1 to 1. */
export type VoiceSound = { samples: Float32Array<ArrayBuffer>; rate: number };
export type VoiceFile = (address: string) => Promise<ArrayBuffer>;
export type VoiceHandlers = {
  /** Gets ready. Mint asks once, before the first line. */ load(file: VoiceFile): Promise<void>;
  /** Speaks a line with one of your voices, `voice.own` of a person. */ say(text: string, voice: string): Promise<VoiceSound>;
};
export type VoiceMessage = { n: number; ask?: "load" | "say" | "file"; text?: string; voice?: string; address?: string; is?: unknown; error?: string };

export function openVoices(on: VoiceHandlers) {
  addEventListener("message", function hear(event: MessageEvent) {
    const port = event.ports[0];
    if (event.source !== window.parent || (event.data as { mintVoice?: unknown } | null)?.mintVoice !== VOICE_PAGE || !port) return;
    removeEventListener("message", hear);
    let count = 0;
    const waiting = new Map<number, { resolve(file: ArrayBuffer): void; reject(error: Error): void }>();
    const file: VoiceFile = (address) => new Promise((resolve, reject) => { waiting.set(++count, { resolve, reject }); port.postMessage({ n: count, ask: "file", address } satisfies VoiceMessage); });
    port.onmessage = ({ data }: MessageEvent<VoiceMessage>) => {
      if (!data.ask) {
        const wait = waiting.get(data.n);
        waiting.delete(data.n);
        if (data.is instanceof ArrayBuffer) wait?.resolve(data.is); else wait?.reject(new Error(data.error ?? "This file couldn’t be loaded."));
        return;
      }
      const done = data.ask === "load" ? on.load(file) : data.ask === "say" ? on.say(data.text ?? "", data.voice ?? "") : Promise.reject(new Error("unknown"));
      done.then((is) => port.postMessage({ n: data.n, is: is ?? true } satisfies VoiceMessage, is ? [is.samples.buffer] : []), (error: unknown) => port.postMessage({ n: data.n, error: error instanceof Error ? error.message : String(error) } satisfies VoiceMessage));
    };
  });
}
