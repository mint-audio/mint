"use client";

import { useEffect, useRef, useState } from "react";
import type { PlayerState } from "@/lib/player-protocol";
import { followBeats, songShape, type SongShape } from "@mint/client/song-shape";

const known = new Map<string, SongShape>();

/** How the song is built; null while it loads, offline, or when Mint hasn't measured it, and the player looks plain. */
export function useSongShape(id: string | null): SongShape | null {
  const [loaded, setLoaded] = useState<{ id: string; shape: SongShape | null } | null>(null);
  useEffect(() => {
    if (!id || known.has(id)) return;
    const abort = new AbortController();
    void fetch(`/api/player/analysis/${encodeURIComponent(id)}`, { cache: "no-store", signal: abort.signal })
      .then(async (response) => response.ok ? songShape((await response.json()).result) : null)
      .then((shape) => {
        if (shape) {
          if (known.size >= 50) known.clear();
          known.set(id, shape);
        }
        if (!abort.signal.aborted) setLoaded({ id, shape });
      }).catch(() => undefined);
    return () => abort.abort();
  }, [id]);
  return !id ? null : known.get(id) ?? (loaded?.id === id ? loaded.shape : null);
}

/** Lets the cover around it breathe a little on the beat. Still for people who asked for less motion. */
export function BeatLight({ shape, state }: { shape: SongShape | null; state: PlayerState }) {
  const light = useRef<HTMLSpanElement>(null);
  const follow = useRef<ReturnType<typeof followBeats> | null>(null);
  const beats = shape?.beats;
  useEffect(() => {
    if (!beats?.length) return;
    const quiet = matchMedia("(prefers-reduced-motion: reduce)");
    const mine = follow.current = followBeats(beats, (strong) => {
      const glow = light.current, cover = glow?.parentElement?.querySelector(".now-playing-art");
      if (quiet.matches || !glow || !cover) return;
      const size = strong ? 1 : 0.5, timing = { duration: 450, easing: "ease-out" };
      glow.animate([{ opacity: 0 }, { opacity: 0.3 * size, offset: 0.15 }, { opacity: 0 }], timing);
      cover.animate([{ scale: 1 }, { scale: 1 + 0.018 * size, offset: 0.15 }, { scale: 1 }], timing);
    });
    return () => { mine.stop(); follow.current = null; };
  }, [beats]);
  const playing = state.playing && !state.loading;
  useEffect(() => { follow.current?.at(state.time / 1000, playing); }, [beats, state.time, playing]);
  return <span ref={light} aria-hidden className="beat-light" />;
}
