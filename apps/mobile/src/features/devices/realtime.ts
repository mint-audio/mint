// The account's live event stream: the same WebSocket the browser uses. It carries every device's playback as it
// changes, so nothing about another device has to be polled for.
import { AppState } from "react-native";
import { featuresLive, tellFeatures } from "@mint/client/features";
import { openLiveSocket } from "@mint/client/live-socket";
import type { Client } from "../../types";
import { lockScreen } from "./lockScreen";

export type PlaybackEvent = {
  deviceId: string; deviceName: string; playing: boolean; time: number; duration: number; volume: number;
  shuffle: boolean; repeat: number; trackId: string | null; sleepAt?: number | null; scrubbing: boolean; reportedAt: string;
  along?: boolean; startedAt?: number | null; nextId?: string | null;
};

/** Stays connected while the app is open, its lock screen shows another device or `keep` says so; otherwise coming back reconnects at once. */
export function openRealtime(client: Client, onPlayback: (event: PlaybackEvent) => void, onLive: (live: boolean) => void, onJoinRequest: () => void, keep = () => false) {
  const live = openLiveSocket({
    url: `${client.server.replace(/^http/, "ws")}/ws`,
    ticket: async () => (await client.request<{ ticket: string | null }>("/api/realtime/ticket")).ticket,
    onEvent: event => {
      const { type, data } = event as { type: string; data: unknown };
      if (type === "playback") onPlayback(data as PlaybackEvent);
      else if (type === "feature") tellFeatures(data);
      // Only admins receive this one.
      else if (type === "access-request" && (data as { requested?: boolean }).requested) onJoinRequest();
    },
    onStatus: status => { featuresLive(status === "live"); onLive(status === "live"); },
  });
  const rest = () => { if (AppState.currentState === "background" && !lockScreen.shown && !keep()) live.rest(); };
  rest();
  lockScreen.onHide = rest;
  const app = AppState.addEventListener("change", state => {
    if (state === "active") live.wake();
    else rest();
  });
  return () => { lockScreen.onHide = undefined; app.remove(); live.close(); };
}
