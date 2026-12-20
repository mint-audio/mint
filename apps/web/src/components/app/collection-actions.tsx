"use client";

import { Play, Shuffle } from "lucide-react";
import type { PlayerCollection } from "@/lib/player-protocol";
import { PlaylistActions } from "./music-track-list";
import { usePlayer } from "./player";

export function CollectionActions({
  collection,
  empty = false,
  label = "library",
  hero = false,
}: {
  collection: PlayerCollection;
  empty?: boolean;
  label?: string;
  /** Spotify-style round play button with an icon shuffle, for page headers. */
  hero?: boolean;
}) {
  const player = usePlayer();
  if (!player) return null;

  const play = (shuffle: boolean) => void player.command({ action: "collection", collection, shuffle });
  const disabled = !player.ready || player.busy || empty;
  if (hero) return <PlaylistActions title={label} disabled={disabled} onPlay={() => play(false)} onShuffle={() => play(true)} className="" />;
  return (
    <div className="flex flex-wrap items-center gap-2">
      <button
        type="button"
        aria-busy={player.busy}
        disabled={disabled}
        onClick={() => play(false)}
        className="inline-flex min-h-11 items-center gap-2 rounded-full bg-mint px-5 py-2.5 text-sm font-bold text-mint-ink hover:bg-mint-strong disabled:cursor-not-allowed disabled:opacity-40"
      >
        <Play className="size-4" fill="currentColor" aria-hidden />
        {player.busy ? "Loading music…" : `Play ${label}`}
      </button>
      <button
        type="button"
        disabled={disabled}
        onClick={() => play(true)}
        className="inline-flex min-h-11 items-center gap-2 rounded-full bg-elevated px-4 py-2.5 text-sm font-semibold text-fg hover:bg-hover disabled:cursor-not-allowed disabled:opacity-40"
      >
        <Shuffle className="size-4" aria-hidden />
        Shuffle
      </button>
    </div>
  );
}
