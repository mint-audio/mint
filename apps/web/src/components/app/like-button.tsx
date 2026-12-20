"use client";

import clsx from "clsx";
import { useEffect } from "react";
import { Heart } from "lucide-react";
import { useToast } from "@/components/ui/toast";
import { likesStore, useLikes, type LikeTarget } from "./likes-store";
import { openPlaylistPicker } from "./playlist-picker";

/** Likes a song, or takes the like away, and says so. */
export function useLike(target: LikeTarget | null, title: string) {
  const store = likesStore();
  useLikes(store);
  const { showToast } = useToast();
  useEffect(() => { void store.load(); }, [store]);
  const liked = !!target && store.isLiked(target);
  const toggle = async () => {
    if (!target) return;
    const next = !liked;
    const saved = await store.set(target, next);
    if (!saved) {
      showToast(next ? `Couldn’t save “${title}” to Liked Songs.` : `Couldn’t remove “${title}” from Liked Songs.`, "error");
      return;
    }
    if (!next) { showToast("Removed from Liked Songs"); return; }
    const trackId = "trackId" in target ? target.trackId : null;
    showToast("Added to Liked Songs", "success", {
      label: "Change",
      onAction: () => openPlaylistPicker({ title, nameNewAfterTitle: true, knownTrackIds: trackId ? [trackId] : undefined,
        trackIds: async () => ["trackId" in target ? target.trackId : await target.resolve()] }),
    });
  };
  return { liked, toggle };
}

/**
 * The one heart used by the player, now playing and every song row. `target` is a library track, or a
 * song that is added to the library first (it shows liked immediately and is saved once it's there).
 */
export function LikeButton({ target, title, size = "md", className }: {
  target: LikeTarget | null; title: string; size?: "sm" | "md"; className?: string;
}) {
  const { liked, toggle } = useLike(target, title);
  if (!target) return null;
  return <button type="button" aria-pressed={liked} aria-label={liked ? "Remove from Liked Songs" : "Save to Liked Songs"}
    title={liked ? "Remove from Liked Songs" : "Save to Liked Songs"} data-liked={liked || undefined}
    onClick={(event) => { event.stopPropagation(); void toggle(); }}
    className={clsx("like-button grid shrink-0 place-items-center rounded-full transition-colors focus-visible:outline-2 focus-visible:outline-mint",
      size === "sm" ? "size-9" : "size-11", liked ? "text-mint" : "text-muted hover:text-fg", className)}>
    <Heart key={String(liked)} className={clsx(size === "sm" ? "size-4" : "size-5", liked && "like-pop fill-current")} aria-hidden />
  </button>;
}
