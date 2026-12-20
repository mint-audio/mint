"use client";

import { useEffect, useRef, useState, type CSSProperties, type RefObject } from "react";
import { Maximize2 } from "lucide-react";
import type { PlayerCommand, PlayerState } from "@/lib/player-protocol";
import { useSources } from "@/browser/sources";
import { followVideo, noVideo, videoPath, videoStart, type MusicVideo } from "@/browser/music-video";

export type VideoSwitch = MusicVideo & { choose: (on: boolean) => void };

/** The Song/Video switch for one song; nothing is offered without one. */
export function useMusicVideo(song: string | null): VideoSwitch {
  const { videos } = useSources(), trackId = videos ? song : null;
  const [current, setCurrent] = useState<{ id: string; video: MusicVideo } | null>(null);
  const follower = useRef<ReturnType<typeof followVideo> | null>(null);
  useEffect(() => {
    if (!trackId) return;
    const following = followVideo((...args) => fetch(...args), trackId, (video) => setCurrent({ id: trackId, video }));
    follower.current = following;
    return () => { following.close(); follower.current = null; };
  }, [trackId]);
  const video = current && current.id === trackId ? current.video : noVideo;
  return { ...video, choose: (on) => void follower.current?.choose(on) };
}

export function SongVideoSwitch({ video }: { video: VideoSwitch }) {
  const on = video.showing || video.preparing;
  return <div role="group" aria-label="Song or video" className="song-video-switch" style={{ "--side": on ? 1 : 0 } as CSSProperties}>
    <button type="button" aria-pressed={!on} onClick={() => video.choose(false)}>Song</button>
    <button type="button" aria-pressed={on} aria-busy={video.preparing} onClick={() => video.choose(true)}>Video</button>
  </div>;
}

type Clock = { playing: boolean; time: number; duration: number };

/** While this is on screen the song is paused; when it goes, for whatever reason, the song carries on. */
export function VideoScreen({ trackId, title, song, volume, element, onClock, onEnded, onFail }: {
  trackId: string; title: string; volume: number;
  /** The song's own player, always up to date: it may have moved on by the time the video goes. */
  song: RefObject<{ state: PlayerState; command: (command: PlayerCommand) => Promise<boolean> }>;
  element: RefObject<HTMLVideoElement | null>; onClock: (clock: Clock) => void; onEnded: () => void; onFail: () => void;
}) {
  useEffect(() => {
    const video = element.current;
    if (!video) return;
    const { state: before, command: send } = song.current;
    if (before.playing) { void send({ action: "pause" }); void video.play().catch(() => undefined); }
    return () => {
      const playing = !video.paused || video.ended;
      const { time, length } = { time: video.currentTime, length: video.duration };
      const after = song.current.state;
      video.pause();
      // Same length: the song picks up where the video was.
      if (after.track?.id === trackId && !video.ended && videoStart(time, after.duration / 1000, length)) {
        void send({ action: "seek", value: time * 1000 });
      }
      if (playing) void send({ action: "resume" });
    };
  }, [element, song, trackId]);
  useEffect(() => { if (element.current) element.current.volume = volume / 100; }, [element, volume]);
  const tick = () => {
    const video = element.current;
    if (video) onClock({ playing: !video.paused, time: video.currentTime * 1000, duration: (video.duration || 0) * 1000 });
  };
  return <div className="music-video">
    <video ref={element} src={`${videoPath(trackId)}/file`} playsInline preload="auto" aria-label={`Music video for ${title}`}
      onLoadedMetadata={(event) => {
        const { time, duration } = song.current.state;
        event.currentTarget.currentTime = videoStart(time / 1000, duration / 1000, event.currentTarget.duration);
        tick();
      }}
      onTimeUpdate={tick} onPlay={tick} onPause={tick} onDurationChange={tick} onEnded={onEnded} onError={onFail}
      onClick={(event) => { const video = event.currentTarget; if (video.paused) void video.play(); else video.pause(); }} />
    <button type="button" aria-label="Full screen" title="Full screen" onClick={() => {
      const video = element.current as (HTMLVideoElement & { webkitEnterFullscreen?: () => void }) | null;
      if (video?.requestFullscreen) void video.requestFullscreen(); else video?.webkitEnterFullscreen?.();
    }}><Maximize2 className="size-4" /></button>
  </div>;
}
