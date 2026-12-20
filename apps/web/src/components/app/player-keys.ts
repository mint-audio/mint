import { useEffect, useLayoutEffect, useRef } from "react";
import type { PlayerCommand, PlayerState } from "@/lib/player-protocol";
import { keyFocus, overlayOpen, playerKey } from "@/lib/shortcuts";
import { useLike } from "./like-button";
import { likeableTrack } from "./likes-store";
import { cycleShuffle } from "./player-controls";

type Command = (command: PlayerCommand) => unknown;
let loud = 100;
export function toggleMute(state: PlayerState, command: Command) {
  if (state.volume) loud = state.volume;
  void command({ action: "volume", value: state.volume ? 0 : loud });
}

/** The player's keys, for whichever of the bar and Now Playing is in front: each drives what it shows. */
export function usePlayerKeys(on: boolean, state: PlayerState, command: Command) {
  const { track } = state;
  const { toggle: like } = useLike(track?.type === "track" && likeableTrack(track.id) ? { trackId: track.id } : null, track?.title ?? "");
  const latest = useRef({ state, command, like });
  useLayoutEffect(() => { latest.current = { state, command, like }; });
  useEffect(() => {
    if (!on) return;
    let clicked = false;
    const pointer = () => { clicked = true; };
    const keyboard = (event: KeyboardEvent) => {
      if (event.key === "Tab") clicked = false;
      const { state, command, like } = latest.current;
      if (event.defaultPrevented || !state.track) return;
      const key = playerKey(event, keyFocus(event.target, clicked));
      if (!key || overlayOpen(true)) return;
      event.preventDefault();
      // Firefox presses a focused button when Space is let go.
      if (key === "toggle") window.addEventListener("keyup", (up) => { if (up.code === "Space") up.preventDefault(); }, { capture: true, once: true });
      const volume = (by: number) => command({ action: "volume", value: Math.max(0, Math.min(100, Math.round(state.volume + by))) });
      if (key === "louder") return void volume(5);
      if (key === "quieter") return void volume(-5);
      if (event.repeat) return;
      if (key === "mute") toggleMute(state, command);
      else if (key === "shuffle") cycleShuffle(state, command);
      else if (key === "like") void like();
      else if (key === "forward" || key === "back") {
        if (state.duration) void command({ action: "seek", value: Math.max(0, Math.min(state.duration, state.time + (key === "forward" ? 10_000 : -10_000))) });
      } else void command({ action: key });
    };
    window.addEventListener("pointerdown", pointer, true);
    window.addEventListener("keydown", keyboard);
    return () => { window.removeEventListener("pointerdown", pointer, true); window.removeEventListener("keydown", keyboard); };
  }, [on]);
}
