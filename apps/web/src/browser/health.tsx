import { Component, type ReactNode } from "react";
import { createTelemetry, type TelemetryEvent } from "@mint/client/telemetry";

const key = "mint.health";
/** "Chrome 142 on Android", never the full user agent. */
function platform() {
  const agent = typeof navigator === "undefined" ? "" : navigator.userAgent;
  const browser = /Edg\/(\d+)/.exec(agent) ? `Edge ${/Edg\/(\d+)/.exec(agent)![1]}` : /Firefox\/(\d+)/.exec(agent) ? `Firefox ${/Firefox\/(\d+)/.exec(agent)![1]}`
    : /Chrome\/(\d+)/.exec(agent) ? `Chrome ${/Chrome\/(\d+)/.exec(agent)![1]}` : /Version\/(\d+).*Safari/.exec(agent) ? `Safari ${/Version\/(\d+)/.exec(agent)![1]}` : "Browser";
  const system = /Android/.test(agent) ? "Android" : /iPhone|iPad/.test(agent) ? "iOS" : /Windows/.test(agent) ? "Windows" : /Mac OS/.test(agent) ? "macOS" : /Linux/.test(agent) ? "Linux" : "unknown";
  return `${browser} on ${system}`;
}

export const health = createTelemetry({
  app: "web", release: "", platform: platform(),
  load: () => { try { return JSON.parse(localStorage.getItem(key) ?? "[]") as TelemetryEvent[]; } catch { return []; } },
  save: (events) => { try { if (events.length) localStorage.setItem(key, JSON.stringify(events)); else localStorage.removeItem(key); } catch { /* Storage is optional. */ } },
  // Signed-out reports wait for the next sign-in.
  send: async (body) => {
    const response = await fetch("/api/telemetry", { method: "POST", credentials: "same-origin", redirect: "error", keepalive: JSON.stringify(body).length < 60_000,
      headers: { "content-type": "application/json" }, body: JSON.stringify(body) });
    // A report the server can't read would only fail again.
    return response.ok || response.status === 400 || response.status === 413;
  },
});

export function watchErrors() {
  window.addEventListener("error", (event) => { if (event.error || event.message) health.error(event.error ?? event.message); });
  window.addEventListener("unhandledrejection", (event) => health.error(event.reason));
  document.addEventListener("visibilitychange", () => { if (document.visibilityState === "hidden") void health.flush(); });
}

/** Keeps a broken page from becoming a blank one. */
export class ErrorScreen extends Component<{ children: ReactNode }, { failed: boolean }> {
  override state = { failed: false };
  static getDerivedStateFromError() { return { failed: true }; }
  override componentDidCatch(error: unknown, info: { componentStack?: string | null }) {
    health.error(error, { kind: "crash", details: info.componentStack ?? "" });
    void health.flush();
  }
  override render() {
    if (!this.state.failed) return this.props.children;
    return <main className="grid min-h-dvh place-items-center bg-bg p-6 text-center text-fg"><div>
      <h1 className="text-2xl font-extrabold">Something went wrong</h1>
      <p className="mt-2 max-w-sm text-muted">Mint hit a problem and told your server about it. Reload to keep listening.</p>
      <button type="button" onClick={() => window.location.reload()} className="mt-6 min-h-11 rounded-full bg-mint px-6 font-bold text-mint-ink focus-visible:outline-2 focus-visible:outline-mint">Reload</button>
    </div></main>;
  }
}
