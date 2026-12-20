import { useSyncExternalStore } from "react";
import { pluginArtistId } from "@mint/client/plugins";

/** A catalog song a radio can open with; mirrors the browser's song rows without importing them. */
export type RadioSong = { videoId: string | null; title: string; importable: boolean; artist?: string | null; album?: string | null;
  thumbnail_url?: string | null; duration_seconds?: number | null; artistId?: string | null };
export type RadioSeed = { kind: "artist" | "song" | "album"; title: string; artistId?: string | null; artistName?: string | null; /** Album seeds: the catalog album page, when known. */ albumId?: string | null; song?: RadioSong | null;
  /** Songs already on screen for the seed artist, so the first pick needs no network round trip. */
  songs?: RadioSong[] };

/** Browser-only actions that shared menus (player, search results) offer when the static browser app has registered them. */
export type BrowserActions = {
  startRadio: (seed: RadioSeed) => void;
  /** Keeps an artist's play/shuffle going: acquires the rest of the catalog and queues it as it becomes ready. */
  continueArtist: (request: { artistId: string; queued: RadioSong[]; shuffle: boolean }) => void;
  following: (artistId: string) => boolean;
  toggleFollow: (artist: { id: string; name: string; thumbnailUrl?: string | null }) => Promise<boolean>;
};

/** Which songs an administrator removes: one, a library album, or everything nobody uses. */
export type RemovalTarget = { song: string; title: string } | { album: string; title: string } | { unused: true };
/** Registered for administrators only, so other members' menus never offer them. */
export type AdminActions = {
  versions: (song: { id: string; title: string; artist?: string | null }) => void;
  remove: (target: RemovalTarget) => void;
};

let admin: AdminActions | null = null;
let current: BrowserActions | null = null;
let version = 0;
const listeners = new Set<() => void>();

export function registerBrowserActions(actions: BrowserActions | null) {
  current = actions;
  notifyBrowserActions();
  return () => { if (current === actions) { current = null; notifyBrowserActions(); } };
}

/** Call when follow state changes so menus re-render. */
export function notifyBrowserActions() {
  version++;
  for (const listener of listeners) listener();
}

const subscribe = (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; };

export function useBrowserActions(): BrowserActions | null {
  useSyncExternalStore(subscribe, () => version, () => 0);
  return current;
}

export function registerAdminActions(actions: AdminActions) {
  admin = actions;
  notifyBrowserActions();
  return () => { if (admin === actions) { admin = null; notifyBrowserActions(); } };
}

export function useAdminActions(): AdminActions | null {
  useSyncExternalStore(subscribe, () => version, () => 0);
  return admin;
}

export const catalogArtistId = (value: string | null | undefined) => value && (/^UC[A-Za-z0-9_-]{22}$/.test(value) || pluginArtistId.test(value)) ? value : null;
