import React, { useEffect, useRef, useState } from "react";
import { AppState, Pressable, StyleSheet, View } from "react-native";
import { Text } from "../../ui/text";
import { useEvent } from "expo";
import { useVideoPlayer, VideoView } from "expo-video";
import { Maximize2 } from "../../ui/icons";
import Reanimated, { FadeIn, useAnimatedStyle, withSpring } from "react-native-reanimated";
import type { Client } from "../../types";
import { followVideo, noVideo, videoStart, type MusicVideo } from "../../services/catalog";
import { END_OF_SONG } from "@mint/client/sleep";
import { useSources } from "../sources";
import type { NativePlayer } from "./engine";
import { styles as themed } from "../../ui/theme";

export type VideoSwitch = MusicVideo & { choose(on: boolean): void };

/** The Song/Video switch for one song; nothing is offered without one. */
export function useMusicVideo(client: Client, song?: string): VideoSwitch {
  const trackId = useSources().videos ? song : undefined;
  const [current, setCurrent] = useState<{ id: string; video: MusicVideo }>();
  const follower = useRef<ReturnType<typeof followVideo>>(undefined);
  useEffect(() => {
    if (!trackId) return;
    const following = followVideo(client.fetch, trackId, video => setCurrent({ id: trackId, video }));
    follower.current = following;
    // Out of sight only the song plays on.
    const app = AppState.addEventListener("change", state => { if (state === "background") void following.choose(false); });
    return () => { app.remove(); following.close(); follower.current = undefined; };
  }, [client, trackId]);
  const video = current && current.id === trackId ? current.video : noVideo;
  return { ...video, choose: on => void follower.current?.choose(on) };
}

const SIDE = 76;

export function SongVideoSwitch({ video }: { video: VideoSwitch }) {
  const on = video.showing || video.preparing;
  const thumb = useAnimatedStyle(() => ({ transform: [{ translateX: withSpring(on ? SIDE : 0, { damping: 20, stiffness: 260 }) }] }));
  return <View style={s.switch}>
    <Reanimated.View style={[s.thumb, thumb]} />
    {(["Song", "Video"] as const).map(label => {
      const active = (label === "Video") === on;
      return <Pressable key={label} accessibilityRole="button" accessibilityLabel={label} hitSlop={6}
        accessibilityState={{ selected: active, busy: label === "Video" && video.preparing }}
        onPress={() => video.choose(label === "Video")} style={s.side}>
        <Text style={[s.label, active && s.labelOn, label === "Video" && video.preparing && { opacity: 0.55 }]}>{label}</Text>
      </Pressable>;
    })}
  </View>;
}

/** The song's player, with the video's clock and transport while the video is on screen. */
export type VideoClock = Pick<NativePlayer, "playing" | "position" | "duration" | "loading" | "toggle" | "seek" | "next" | "previous">;

/** While this is on screen the song is paused; when it goes, for whatever reason, the song carries on. */
export function VideoScreen({ client, song, trackId, width, onClock, onLeave }: {
  client: Client; trackId: string; width: number;
  /** The song's own player, always up to date: it may have moved on by the time the video goes. */
  song: React.RefObject<NativePlayer>;
  onClock(clock?: VideoClock): void; onLeave(): void;
}) {
  const [start] = useState(() => ({ position: song.current.position, duration: song.current.duration, playing: song.current.playing }));
  const view = useRef<VideoView>(null);
  const player = useVideoPlayer(client.video(trackId), player => {
    player.timeUpdateEventInterval = 0.25;
    player.staysActiveInBackground = false;
    player.showNowPlayingNotification = false;
    if (start.playing) player.play();
  });
  const { status } = useEvent(player, "statusChange", { status: player.status });
  const { isPlaying } = useEvent(player, "playingChange", { isPlaying: player.playing });
  const { currentTime } = useEvent(player, "timeUpdate", { currentTime: 0, currentLiveTimestamp: null, currentOffsetFromLive: null, bufferedPosition: 0 });
  const last = useRef({ time: 0, length: 0, playing: start.playing });
  if (status === "readyToPlay") last.current = { time: currentTime, length: player.duration, playing: isPlaying };
  // Leaving the app pauses the video just before this hears about it; that pause isn't the listener's.
  const stopped = useRef(0);
  useEffect(() => {
    const changed = player.addListener("playingChange", ({ isPlaying }) => { if (!isPlaying) stopped.current = Date.now(); });
    return () => changed.remove();
  }, [player]);
  const paused = useRef(false);
  const { slept } = song.current;
  useEffect(() => { if (slept) { paused.current = true; player.pause(); } }, [slept, player]);
  const leave = useRef(onLeave);
  leave.current = onLeave;

  useEffect(() => {
    if (start.playing && song.current.playing) song.current.toggle();
    return () => {
      const { time, length, playing } = last.current, now = song.current;
      // Same length: the song picks up where the video was.
      const at = now.current?.id === trackId ? videoStart(time, now.duration, length) : 0;
      if (at) now.seek(at);
      const cutOff = !paused.current && Date.now() - stopped.current < 1500;
      if ((playing || cutOff) && !now.playing) now.toggle();
    };
  }, [song, start, trackId]);

  const placed = useRef(false);
  useEffect(() => {
    if (status === "error") leave.current();
    if (status !== "readyToPlay" || placed.current) return;
    placed.current = true;
    const at = videoStart(start.position, start.duration, player.duration);
    if (at) player.currentTime = at;
  }, [status, player, start]);

  useEffect(() => {
    const ended = player.addListener("playToEnd", () => {
      if (song.current.sleepAt === END_OF_SONG) { paused.current = true; song.current.sleepUntil(null); }
      else song.current.next();
      leave.current();
    });
    return () => ended.remove();
  }, [player, song]);

  const tell = useRef(onClock);
  tell.current = onClock;
  useEffect(() => {
    tell.current({
      playing: isPlaying, position: currentTime, duration: player.duration || 0, loading: status === "loading",
      toggle: () => { paused.current = player.playing; if (player.playing) player.pause(); else player.play(); },
      seek: seconds => { player.currentTime = seconds; },
      next: () => { song.current.next(); leave.current(); },
      previous: () => { if (player.currentTime > 3) player.currentTime = 0; else { song.current.previous(); leave.current(); } },
    });
  }, [isPlaying, currentTime, status, player, song]);
  useEffect(() => () => tell.current(undefined), []);

  return <Reanimated.View entering={FadeIn.duration(220)} style={[s.screen, { width, height: width * 9 / 16 }]}>
    <VideoView ref={view} player={player} style={StyleSheet.absoluteFill} contentFit="contain" nativeControls={false} />
    <Pressable accessibilityRole="button" accessibilityLabel="Full screen" hitSlop={8} onPress={() => void view.current?.enterFullscreen()} style={s.full}>
      <Maximize2 size={18} color="#fff" />
    </Pressable>
  </Reanimated.View>;
}

const s = themed(() => ({
  switch: { flexDirection: "row", padding: 3, borderRadius: 21, backgroundColor: "rgba(255,255,255,0.14)" },
  thumb: { position: "absolute", top: 3, left: 3, bottom: 3, width: SIDE, borderRadius: 19, backgroundColor: "rgba(255,255,255,0.22)" },
  side: { width: SIDE, height: 34, alignItems: "center", justifyContent: "center" },
  label: { color: "rgba(255,255,255,0.7)", fontSize: 14, fontWeight: "700" },
  labelOn: { color: "#fff" },
  screen: { borderRadius: 14, overflow: "hidden", backgroundColor: "#000" },
  full: { position: "absolute", right: 8, bottom: 8, width: 40, height: 40, borderRadius: 20, alignItems: "center", justifyContent: "center", backgroundColor: "rgba(0,0,0,0.5)" },
}));
