"use client";

import { Maximize2 } from "lucide-react";
import type { PlayerCommand, PlayerState } from "@/lib/player-protocol";
import { FeaturePanelCard } from "@/browser/features/panel";
import { LyricsPanel, PlayerQueue } from "./player-panels";

/** The phone Now Playing page is one scroll: artwork and controls first, then these cards, like Spotify's player. */
export function NowPlayingCards({ state, command, canSing, onExpandLyrics }: {
  state: PlayerState; command: (command: PlayerCommand) => void; canSing: boolean; onExpandLyrics: () => void;
}) {
  const track = state.track;
  if (!track) return null;
  return <div className="now-playing-cards flex flex-col gap-4 px-4 pb-10 pt-2">
    {track.type === "track" && <section aria-label="Lyrics" className="relative overflow-hidden rounded-2xl">
      <LyricsPanel state={state} command={command} className="now-playing-lyrics-card" canSing={canSing} onSing={onExpandLyrics} before={<div className="relative z-10 flex items-center justify-between px-5 pt-4">
        <h3 className="text-base font-bold text-white">Lyrics</h3>
        <button type="button" onClick={onExpandLyrics} aria-label="Open lyrics full screen"
          className="grid size-10 place-items-center rounded-full bg-black/30 text-white hover:bg-black/45"><Maximize2 className="size-4" aria-hidden /></button>
      </div>} />
    </section>}
    {track.type === "track" && <FeaturePanelCard song={track.id} />}
    <section aria-label="Queue" className="rounded-2xl bg-elevated/70 p-4">
      <PlayerQueue state={state} command={command} />
    </section>
  </div>;
}
