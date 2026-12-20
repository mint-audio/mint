"use client";

import type { RealtimeEvent } from "@mint/core/events";
import { openLiveSocket } from "@mint/client/live-socket";
import { createContext, useContext, useEffect, useRef, useState, useSyncExternalStore } from "react";

type Listener = (e: RealtimeEvent) => void;
type Status = "connecting" | "live" | "offline";

interface Hub {
  subscribe(fn: Listener): () => void;
  status(): Status;
  onStatus(fn: () => void): () => void;
}

const Ctx = createContext<Hub | null>(null);

/** One shared WebSocket per tab that reconnects by itself. */
export function RealtimeProvider({ children, enabled = true }: { children: React.ReactNode; enabled?: boolean }) {
  const listeners = useRef(new Set<Listener>());
  const statusListeners = useRef(new Set<() => void>());
  const status = useRef<Status>(enabled ? "connecting" : "offline");

  const [hub] = useState<Hub>(() => ({
    subscribe(fn) {
      listeners.current.add(fn);
      return () => void listeners.current.delete(fn);
    },
    status: () => status.current,
    onStatus(fn) {
      statusListeners.current.add(fn);
      return () => void statusListeners.current.delete(fn);
    },
  }));

  useEffect(() => {
    if (!enabled) {
      status.current = "offline";
      statusListeners.current.forEach((f) => f());
      return;
    }
    const { protocol, host } = window.location;
    const live = openLiveSocket({
      url: `${protocol === "https:" ? "wss" : "ws"}://${host}/ws`,
      ticket: async (signal) => {
        const response = await fetch("/api/realtime/ticket", { cache: "no-store", signal });
        return response.ok ? ((await response.json()) as { ticket: string | null }).ticket : null;
      },
      onEvent: (event) => listeners.current.forEach((f) => f(event as RealtimeEvent)),
      onStatus: (next) => { status.current = next; statusListeners.current.forEach((f) => f()); },
      onSessionEnded: () => window.dispatchEvent(new Event("mint:session-expired")),
    });
    const onVisible = () => { if (document.visibilityState === "visible") live.wake(); };
    document.addEventListener("visibilitychange", onVisible);
    window.addEventListener("online", live.reconnect);
    return () => {
      document.removeEventListener("visibilitychange", onVisible);
      window.removeEventListener("online", live.reconnect);
      live.close();
    };
  }, [enabled]);

  return <Ctx.Provider value={hub}>{children}</Ctx.Provider>;
}

function useHub() {
  const hub = useContext(Ctx);
  if (!hub) throw new Error("RealtimeProvider missing");
  return hub;
}

export function useRealtimeStatus(): Status {
  const hub = useHub();
  return useSyncExternalStore(hub.onStatus, hub.status, () => "connecting");
}

/** Like `useRealtime`, but does nothing where no provider is mounted. */
export function useOptionalRealtime(handler: Listener) {
  const hub = useContext(Ctx);
  const ref = useRef(handler);
  useEffect(() => {
    ref.current = handler;
  });
  useEffect(() => hub?.subscribe((e) => ref.current(e)), [hub]);
}

export function useRealtime(handler: Listener) {
  const hub = useHub();
  const ref = useRef(handler);
  useEffect(() => {
    ref.current = handler;
  });
  useEffect(() => hub.subscribe((e) => ref.current(e)), [hub]);
}
