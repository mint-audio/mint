import { useEffect, useRef, useState } from "react";
import { AppState } from "react-native";
import { createAudioPlayer, type AudioPlayer } from "expo-audio";
import type { ScreenProps } from "../../types";

const FADE_MS = 700, STEP_MS = 50;

function fade(player: AudioPlayer, to: number, done?: () => void) {
  const from = player.volume, steps = FADE_MS / STEP_MS;
  let step = 0;
  const timer = setInterval(() => {
    player.volume = from + (to - from) * Math.min(1, ++step / steps);
    if (step >= steps) { clearInterval(timer); done?.(); }
  }, STEP_MS);
  return () => clearInterval(timer);
}

/** Plays the song of the slide that is open at `volume` (0 to 100), each fading into the next. The listener's own music waits meanwhile. */
export function useSlideSong({ client, player: own }: Pick<ScreenProps, "client" | "player">, id: string | undefined, quiet: boolean, volume = 100) {
  const level = useRef(volume / 100);
  level.current = volume / 100;
  const [away, setAway] = useState(false);
  const still = quiet || away;
  const wanted = useRef(still);
  wanted.current = still;
  const song = useRef<AudioPlayer | undefined>(undefined);
  const fading = useRef(() => {});
  const start = useRef(own).current;
  useEffect(() => {
    if (!start?.playing) return;
    start.toggle();
    return () => start.toggle();
  }, [start]);
  useEffect(() => {
    const change = AppState.addEventListener("change", now => setAway(now !== "active"));
    return () => change.remove();
  }, []);
  useEffect(() => {
    if (!id) return;
    let left = false, stop = () => {}, loading: { remove(): void } | undefined, player: AudioPlayer | undefined;
    void client.audio({ id, title: "", artist: "" }).then(source => {
      if (left) return;
      const next = song.current = player = createAudioPlayer(source, { updateInterval: 500, keepAudioSessionActive: true });
      next.volume = 0;
      loading = next.addListener("playbackStatusUpdate", status => {
        if (!status.isLoaded) return;
        loading?.remove();
        // Most songs are at their strongest about a third in.
        if (status.duration > 60) void next.seekTo(Math.min(status.duration * 0.35, status.duration - 45)).catch(() => { /* The slide was left meanwhile. */ });
        if (!wanted.current) next.play();
        stop = fading.current = fade(next, level.current);
      });
    }).catch(() => { /* A song that can't play leaves its slide silent. */ });
    return () => {
      left = true;
      // A song that loads only now mustn't start on a player that is about to go.
      loading?.remove();
      stop();
      if (song.current === player) song.current = undefined;
      const old = player;
      if (old) fade(old, 0, () => old.release());
    };
  }, [client, id]);
  useEffect(() => {
    if (!song.current?.isLoaded) return;
    fading.current();
    song.current.volume = volume / 100;
  }, [volume]);
  useEffect(() => { if (still) song.current?.pause(); else song.current?.play(); }, [still]);
}
