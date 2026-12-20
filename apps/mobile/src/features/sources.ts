// What this server can do, which its session says. The last answer is kept, so the app opens as it was and stays so offline.
import { useSyncExternalStore } from "react";
import { setFeatures } from "@mint/client/features";
import { currentSources, onSources, setSources } from "@mint/client/plugins";
import type { Client } from "../types";

type Kept = { sources?: unknown; /** Plugins that are features. Missing from an older server. */ features?: unknown; /** The singing button. Missing from an older server too. */ voice?: unknown; /** Who hosts the music. */ host?: unknown; admin: boolean };
export const useSources = () => useSyncExternalStore(onSources, currentSources, currentSources);
export function recallSources(client: Client) {
  const kept = client.read<Kept>("session");
  setSources(kept); setFeatures(kept);
}
export function learnSources(client: Client, session: { sources?: unknown; features?: unknown; voice?: unknown; host?: unknown; user?: { role?: string } }) {
  const kept: Kept = { sources: session.sources, features: session.features, voice: session.voice, host: session.host, admin: session.user?.role === "admin" };
  client.write("session", kept);
  setSources(kept); setFeatures(kept);
}
export const isAdmin = (client: Client) => !!client.read<Kept>("session")?.admin;
