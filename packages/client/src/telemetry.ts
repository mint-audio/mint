/** Sends an app's errors and screen counts to its own Mint server. Shared by web and mobile. */

export type TelemetryKind = "crash" | "error" | "request";
type ErrorEvent = { type: "error"; kind: TelemetryKind; title: string; stack: string; where: string; trail: string[]; count: number; critical?: true };
type UseEvent = { type: "use"; name: string; count: number };
export type TelemetryEvent = ErrorEvent | UseEvent;
export type TelemetryBody = { app: "web" | "mobile"; release: string; platform: string; events: TelemetryEvent[] };

export type TelemetryOptions = {
  app: TelemetryBody["app"]; release: string; platform: string;
  /** Resolves true when the server took the report. */
  send(body: TelemetryBody): Promise<boolean>;
  /** Keeps unsent events through a crash or restart. */
  load?(): TelemetryEvent[] | undefined;
  save?(events: TelemetryEvent[]): void;
};

const MAX_QUEUE = 40, MAX_TRAIL = 15, SOON = 3000, LATER = 60_000, MAX_WAIT = 15 * 60_000;
/** Things browsers and networks do on their own; nothing in Mint to fix. */
const NOISE = /ResizeObserver loop|AbortError|aborted|Failed to fetch|Load failed|NetworkError|Network request failed|Connect to Mint|Sign in again|-extension:\/\//i;

export function createTelemetry({ app, release, platform, send, load, save }: TelemetryOptions) {
  let events: TelemetryEvent[] = load?.()?.slice(0, MAX_QUEUE) ?? [];
  let trail: string[] = [], screen = "", timer: ReturnType<typeof setTimeout> | undefined, due = Infinity, failures = 0, sending = false;

  function schedule(wait: number) {
    const at = Date.now() + wait;
    if (at >= due) return;
    clearTimeout(timer);
    due = at;
    timer = setTimeout(() => { void flush(); }, wait);
    // Never keeps a test or script alive.
    (timer as { unref?: () => void }).unref?.();
  }
  function add(event: TelemetryEvent, same: (other: TelemetryEvent) => boolean) {
    const seen = events.find(same);
    if (seen) seen.count += event.count;
    else if (events.length < MAX_QUEUE) events.push(event);
    save?.(events);
  }
  function use(name: string) {
    add({ type: "use", name, count: 1 }, (other) => other.type === "use" && other.name === name);
    schedule(failures ? Math.min(LATER * 2 ** failures, MAX_WAIT) : LATER);
  }
  /** One short line about what the person just did; sent only with an error. */
  function step(text: string) { trail = [...trail, text].slice(-MAX_TRAIL); }

  async function flush() {
    clearTimeout(timer); due = Infinity;
    if (sending || !events.length) return;
    const batch = events;
    events = [];
    sending = true;
    let taken = false;
    try { taken = await send({ app, release, platform, events: batch }); } catch { /* Kept and sent later. */ }
    sending = false;
    if (taken) failures = 0;
    else { failures = Math.min(failures + 1, 6); events = [...batch, ...events].slice(0, MAX_QUEUE); }
    save?.(events);
    if (events.length) schedule(Math.min(LATER * 2 ** failures, MAX_WAIT));
  }

  return {
    use, step, flush,
    trail: () => trail,
    opened() { use("open"); schedule(SOON); },
    screen(name: string) {
      if (name === screen) return;
      screen = name;
      step(`screen:${name}`);
      use(`screen:${name}`);
    },
    error(failure: unknown, { kind = "error", where, details, before = trail, critical }: { kind?: TelemetryKind; where?: string; details?: string; /** The steps before it, when it happened in an earlier run. */ before?: string[]; /** Music doesn’t work for somebody. */ critical?: boolean } = {}) {
      const error = failure instanceof Error ? failure : undefined;
      const message = error ? `${error.name}: ${error.message}` : typeof failure === "string" ? failure : "Unknown error";
      // A crash always matters, whatever its words.
      if (kind !== "crash" && NOISE.test(`${message} ${error?.stack ?? ""}`)) return;
      const stack = [error?.stack, details].filter(Boolean).join("\n").slice(0, 6000);
      const place = where ?? (screen ? `screen:${screen}` : "start");
      add({ type: "error", kind, title: message.slice(0, 300), stack, where: place, trail: before, count: 1, ...(critical && { critical }) },
        (other) => other.type === "error" && other.title === message.slice(0, 300) && other.where === place);
      schedule(failures ? Math.min(LATER * 2 ** failures, MAX_WAIT) : SOON);
    },
  };
}
export type Telemetry = ReturnType<typeof createTelemetry>;
