"use client";
import { useEffect, useState } from "react";
import { useRouter } from "@/browser/navigation";
import { blockDone, blockLabel, blockPath, type BlockTarget } from "@mint/client/taste";
import type { PlayerItem } from "@/lib/player-protocol";
import { itemCollection, loadCollection } from "@/lib/browser-catalog";
import { musicRequest } from "@/lib/music-client";
import { useToast } from "@/components/ui/toast";
import { likeableTrack, likesStore, useLikes, type LikeTarget } from "./likes-store";
import { openPlaylistPicker } from "./playlist-picker";

export function TrackMusicActions({ item, close, discoveryAvailable = true, likeKey, resolveTrackId, hideRadio = false }: {
  item: PlayerItem; close: () => void; discoveryAvailable?: boolean;
  /** The browser app offers its own streaming radio instead. */
  hideRadio?: boolean;
  /** For songs not in the library yet: a stable like key and a resolver that adds the song first. */
  likeKey?: string; resolveTrackId?: () => Promise<string>;
}) {
  const library = likeableTrack(item.id);
  const [busy, setBusy] = useState(false), [error, setError] = useState("");
  const router = useRouter(), { showToast } = useToast(), menuClass = "w-full rounded px-3 py-2.5 text-left text-sm text-fg hover:bg-hover focus:bg-hover disabled:opacity-40";
  const likes = likesStore();
  const { loaded } = useLikes(likes);
  const likeTarget: LikeTarget | null = library ? { trackId: item.id } : likeKey && resolveTrackId ? { key: likeKey, resolve: resolveTrackId } : null;
  const liked = likeTarget ? likes.isLiked(likeTarget) : false;
  useEffect(() => { void likes.load(); }, [likes]);
  const run = async (action: () => Promise<void>) => {
    setBusy(true); setError("");
    try { await action(); close(); } catch (error) { setError(error instanceof Error ? error.message : "This music action failed."); }
    finally { setBusy(false); }
  };
  const radio = () => run(async () => {
    const seeds = item.type === "track" ? [item.id] : (await loadCollection(itemCollection(item), new AbortController().signal)).slice(0, 20).map((item) => item.id);
    if (!seeds.length) throw new Error("No playable songs are available to seed this radio.");
    const query = new URLSearchParams({ mode: "radio" }); seeds.forEach((seed) => query.append("seed", seed));
    router.push(`/app/discover/mixes?${query}`);
  });
  const like = () => {
    if (!likeTarget) return;
    close();
    void likes.set(likeTarget, !liked).then((saved) => {
      if (!saved) showToast(liked ? `Couldn’t remove “${item.title}” from Liked Songs.` : `Couldn’t save “${item.title}” to Liked Songs.`, "error");
      else showToast(liked ? "Removed from Liked Songs" : "Added to Liked Songs", liked ? "neutral" : "success");
    });
  };
  const block = (target: BlockTarget, on: boolean) => {
    close();
    const set = (on: boolean) => musicRequest(blockPath(item.id, target).replace("/api/music/", ""), on ? "PUT" : "DELETE");
    const failed = () => showToast("That didn’t save. Try again.", "error");
    void set(on).then(() => showToast(blockDone(target === "song" ? `“${item.title}”` : item.artist!, on), "neutral",
      on ? { label: "Undo", onAction: () => set(false).then(() => undefined, failed) } : undefined), failed);
  };
  const addToPlaylist = () => {
    close();
    openPlaylistPicker({ title: item.title, nameNewAfterTitle: true, knownTrackIds: library ? [item.id] : undefined,
      trackIds: async () => [library ? item.id : await resolveTrackId!()] });
  };
  const addAll = () => {
    close();
    openPlaylistPicker({ title: item.title, nameNewAfterTitle: true, from: item.id,
      trackIds: async () => (await loadCollection(itemCollection(item), new AbortController().signal)).map((song) => song.id) });
  };
  return <div>
    {discoveryAvailable && !hideRadio && <button role="menuitem" disabled={busy} className={menuClass} onClick={() => void radio()}>Start {item.type === "track" ? "song" : item.type} radio</button>}
    {item.type === "track" && <>
      {likeTarget && <button role="menuitem" className={menuClass} onClick={like}>{liked ? "Remove from Liked Songs" : "Save to Liked Songs"}</button>}
      {(library || resolveTrackId) && <button role="menuitem" className={menuClass} onClick={addToPlaylist}>Add to playlist…</button>}
      {discoveryAvailable && library && (["song", "artist"] as const).map((target) => {
        if (target === "artist" && !item.artist) return null;
        const on = likes.isBlocked(target === "song" ? { id: item.id } : { artist: item.artist });
        return <button key={target} role="menuitem" disabled={!loaded} className={menuClass} onClick={() => block(target, !on)}>{blockLabel(target, on)}</button>;
      })}
    </>}
    {(item.type === "album" || item.type === "playlist") && <button role="menuitem" className={menuClass} onClick={addAll}>Add to playlist…</button>}
    {error && <p role="alert" className="px-3 py-2 text-xs text-warn">{error}</p>}
  </div>;
}
