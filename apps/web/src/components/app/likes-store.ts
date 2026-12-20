import { useSyncExternalStore } from "react";
import { blocked, type Blocks } from "@mint/client/taste";
import { musicRequest } from "@/lib/music-client";

type Request = <T>(path: string, method?: string) => Promise<T>;
export type LikesSnapshot = {
  loaded: boolean;
  /** Library track IDs shown as liked (server state with in-flight changes applied). */
  ids: ReadonlySet<string>;
  /** Songs liked before they reached the library, keyed by the caller (for example `yt:{videoId}`). */
  pending: ReadonlySet<string>;
  /** Songs and artists the listener doesn't want recommended. */
  blocks: Blocks;
};
export type LikeTarget = { trackId: string } | { key: string; resolve: () => Promise<string> };

const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
export const likeableTrack = (id: string | null | undefined): id is string => !!id && uuid.test(id);

/**
 * One account-wide set of liked songs, and of blocked ones, shared by every heart and everything that picks music. Changes apply instantly and are reverted when
 * the server refuses them. Songs that aren't in the library yet are shown liked at once and saved as soon as
 * `resolve` returns their library track ID.
 */
export class LikesStore {
  private server = new Set<string>();
  private desired = new Map<string, boolean>();
  private pendingKeys = new Set<string>();
  private resolved = new Map<string, string>();
  private loaded = false;
  private loading: Promise<void> | null = null;
  private generation = 0;
  private blocks: Blocks = {};
  private listeners = new Set<() => void>();
  private snapshot: LikesSnapshot = { loaded: false, ids: new Set(), pending: new Set(), blocks: {} };

  constructor(private readonly request: Request) {}

  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };
  getSnapshot = () => this.snapshot;

  /** Loads liked IDs once; `refresh` reloads (for example after another tab or page changed likes). */
  load(refresh = false): Promise<void> {
    // An answer already on its way may be from before the change.
    if (this.loading) return refresh ? this.loading.then(() => this.load(true)) : this.loading;
    if (this.loaded && !refresh) return Promise.resolve();
    const generation = this.generation;
    this.loading = this.request<{ likes?: unknown } & Blocks>("preferences")
      .then((profile) => {
        if (generation !== this.generation) return;
        const likes = Array.isArray(profile.likes) ? profile.likes.filter((id): id is string => typeof id === "string") : [];
        this.server = new Set(likes);
        this.blocks = { exclusions: profile.exclusions ?? [], excludedArtists: profile.excludedArtists ?? [] };
        this.loaded = true;
        this.emit();
      })
      .catch(() => undefined)
      .finally(() => { this.loading = null; });
    return this.loading;
  }

  isBlocked = (song: { id?: string | null; artist?: string | null }) => blocked(this.snapshot.blocks, song);

  isLiked(target: LikeTarget) {
    if ("trackId" in target) return this.snapshot.ids.has(target.trackId);
    const id = this.resolved.get(target.key);
    return this.pendingKeys.has(target.key) || (!!id && this.snapshot.ids.has(id));
  }

  /** Sets a like; resolves `true` when saved and `false` when it was reverted. */
  async set(target: LikeTarget, liked: boolean): Promise<boolean> {
    if ("trackId" in target) return this.write(target.trackId, liked);
    const known = this.resolved.get(target.key);
    if (known) return this.write(known, liked);
    if (!liked) {
      this.pendingKeys.delete(target.key);
      this.emit();
      return true;
    }
    this.pendingKeys.add(target.key);
    this.emit();
    let trackId: string;
    try {
      trackId = await target.resolve();
    } catch {
      this.pendingKeys.delete(target.key);
      this.emit();
      return false;
    }
    // The listener unliked it while the song was being added.
    if (!this.pendingKeys.delete(target.key)) { this.emit(); return true; }
    this.resolved.set(target.key, trackId);
    return this.write(trackId, true);
  }

  private async write(trackId: string, liked: boolean) {
    const previous = this.snapshot.ids.has(trackId);
    this.desired.set(trackId, liked);
    this.emit();
    try {
      await this.request(`likes/${encodeURIComponent(trackId)}`, liked ? "PUT" : "DELETE");
      if (this.desired.get(trackId) === liked) {
        this.desired.delete(trackId);
        if (liked) this.server.add(trackId); else this.server.delete(trackId);
        this.emit();
      }
      return true;
    } catch {
      if (this.desired.get(trackId) === liked) {
        this.desired.delete(trackId);
        if (previous) this.server.add(trackId); else this.server.delete(trackId);
        this.emit();
      }
      return false;
    }
  }

  private emit() {
    const ids = new Set(this.server);
    for (const [id, liked] of this.desired) if (liked) ids.add(id); else ids.delete(id);
    this.snapshot = { loaded: this.loaded, ids, pending: new Set(this.pendingKeys), blocks: this.blocks };
    for (const listener of this.listeners) listener();
  }
}

let shared: LikesStore | null = null;
/** The page-wide store, created on first use and kept in sync with music changes made elsewhere. */
export function likesStore() {
  if (!shared) {
    shared = new LikesStore((path, method) => musicRequest(path, method));
    if (typeof window !== "undefined") {
      let timer: number | null = null;
      // Mutations dispatch `mint:music-changed`; coalesce bursts into one reload.
      window.addEventListener("mint:music-changed", () => {
        if (timer !== null) window.clearTimeout(timer);
        timer = window.setTimeout(() => { timer = null; void shared?.load(true); }, 400);
      });
    }
  }
  return shared;
}

const emptySnapshot: LikesSnapshot = { loaded: false, ids: new Set(), pending: new Set(), blocks: {} };
const subscribeNone = () => () => undefined;

export function useLikes(store: LikesStore | null = typeof window === "undefined" ? null : likesStore()) {
  return useSyncExternalStore(store?.subscribe ?? subscribeNone, store?.getSnapshot ?? (() => emptySnapshot), () => emptySnapshot);
}
