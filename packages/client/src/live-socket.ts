/**
 * The account's live event stream, kept open the same way by the browser and the phone. A device that slept or changed
 * network keeps a socket that looks open but is dead; only silence after a ping reveals it.
 */
export type LiveStatus = "connecting" | "live" | "offline";

const PING_MS = 10_000;
const REPLY_MS = 8_000;
/** Someone is looking at the screen again, so a dead socket is given up sooner. */
const WAKE_REPLY_MS = 4_000;
const OPEN_MS = 20_000;

export function openLiveSocket({ url, ticket, onEvent, onStatus, onSessionEnded }: {
  /** The `ws:` or `wss:` address, without a ticket. */
  url: string;
  /** The socket cannot carry the session itself, so each connection presents a fresh one-minute ticket. */
  ticket: (signal: AbortSignal) => Promise<string | null>;
  onEvent: (event: unknown) => void;
  onStatus: (status: LiveStatus) => void;
  onSessionEnded?: () => void;
}) {
  let socket: WebSocket | undefined, asking: AbortController | undefined;
  let retry: ReturnType<typeof setTimeout> | undefined, silence: ReturnType<typeof setTimeout> | undefined;
  let status: LiveStatus = "offline", attempt = 0, closed = false;

  function set(next: LiveStatus) { status = next; onStatus(next); }
  function drop() {
    clearTimeout(retry); clearTimeout(silence);
    silence = undefined;
    asking?.abort(); asking = undefined;
    const old = socket;
    socket = undefined;
    if (old) { old.onopen = old.onmessage = old.onclose = old.onerror = null; old.close(); }
  }
  function later() {
    drop();
    set("offline");
    retry = setTimeout(() => void connect(), Math.min(15_000, 500 * 2 ** attempt++) + Math.random() * 500);
  }
  function reconnect() { attempt = 0; void connect(); }

  async function connect() {
    drop();
    if (closed) return;
    set("connecting");
    silence = setTimeout(later, OPEN_MS);
    const mine = asking = new AbortController();
    const pass = await ticket(mine.signal).catch(() => null);
    if (mine.signal.aborted) return;
    asking = undefined;
    if (!pass) return later();
    let ws: WebSocket;
    try { ws = socket = new WebSocket(`${url}?ticket=${encodeURIComponent(pass)}`); }
    catch { return later(); }
    const heard = () => { clearTimeout(silence); silence = undefined; };
    ws.onopen = () => { heard(); attempt = 0; set("live"); };
    ws.onmessage = (message) => {
      heard();
      try {
        const event = JSON.parse(String(message.data));
        if (event && event.type !== "pong") onEvent(event);
      } catch { /* A malformed event must not stop the stream. */ }
    };
    ws.onerror = later;
    ws.onclose = (event) => { later(); if (event.code === 4401) onSessionEnded?.(); };
  }

  // Waiting for the answer to a ping, not for a quiet spell, stays right in hidden tabs, where timers run once a minute.
  function check(reply: number) {
    if (status !== "live" || silence || socket?.readyState !== 1) return;
    silence = setTimeout(reconnect, reply);
    socket.send("ping");
  }
  const ping = setInterval(() => check(REPLY_MS), PING_MS);
  void connect();

  return {
    /** The page or app is in front again: connect now, or make sure the open socket still answers. */
    wake() { if (status === "offline") reconnect(); else check(WAKE_REPLY_MS); },
    /** The network came back, so a socket opened before that is not worth waiting for. */
    reconnect,
    /** Nobody is watching. Stays closed until `wake`. */
    rest() { drop(); set("offline"); },
    close() { closed = true; clearInterval(ping); drop(); set("offline"); },
  };
}
