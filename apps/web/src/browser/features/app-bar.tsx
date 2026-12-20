import { Pause, Play, SkipBack, SkipForward, Volume2, X } from "lucide-react";
import { useEffect, useReducer, useRef, useState, type PointerEvent } from "react";
import { appPath, appTime, songNow, type AppPlaying } from "@mint/client/app-page";
import { artworkUrl } from "@mint/client/wrapped";
import { Artwork } from "@/components/artwork";
import { LikeButton } from "@/components/app/like-button";
import { PlayerBar, usePlayer } from "@/components/app/player";
import { Transport } from "@/components/app/player-controls";
import { keyFocus, overlayOpen, playerKey } from "@/lib/shortcuts";
import Link from "../link";
import { apps, sinceThen, useApps } from "./apps";
import { useFeature } from "./api";

const clock = (seconds: number) => `${Math.floor(seconds / 60)}:${String(Math.floor(seconds % 60)).padStart(2, "0")}`;
const color = (hue: number, light: number, alpha = 1) => `hsl(${hue} 82% ${light}% / ${alpha})`;
const timeNow = () => { const { playing } = apps.get(); return playing ? appTime(playing.now, sinceThen(playing.since)) : 0; };

/** The bar under every page: that of a plugin's own sound while one is on, otherwise the player's. */
export function PlayingBar() {
  const { playing } = useApps(), player = usePlayer(), others = !!player?.state.playing, sounding = !!playing?.now.playing, command = player?.command;
  // Whichever started last is heard.
  const before = useRef({ others, sounding });
  useEffect(() => {
    const was = before.current;
    before.current = { others, sounding };
    if (sounding && !was.sounding && others) void command?.({ action: "pause" });
    else if (others && !was.others && playing) apps.act({ do: "close" });
  }, [others, sounding, command, playing]);
  return playing ? <AppBar feature={playing.feature} now={playing.now} /> : <PlayerBar />;
}

/** Draws before every frame while the page can be seen. */
function useFrames(draw: () => void) {
  const latest = useRef(draw);
  useEffect(() => { latest.current = draw; });
  useEffect(() => { let frame = requestAnimationFrame(function step() { latest.current(); frame = requestAnimationFrame(step); }); return () => cancelAnimationFrame(frame); }, []);
}

export function AppBar({ feature: id, now }: { feature: string; now: AppPlaying }) {
  const name = useFeature(id)?.name ?? "Plugin", canvas = useRef<HTMLCanvasElement>(null), time = useRef<HTMLSpanElement>(null), line = useRef<HTMLSpanElement>(null), [, redraw] = useReducer((n: number) => n + 1, 0);
  const song = songNow(now.songs, timeNow()), href = appPath(id, now), volume = now.volume ?? 1, { length } = now;
  // Choosing a volume shows at once; the page says the same a moment later.
  const [aimedVolume, setAimedVolume] = useState<number | null>(null);
  useEffect(() => setAimedVolume(null), [volume]);
  const loudness = Math.min(1, aimedVolume ?? volume);
  const aimed = useRef<number | null>(null), place = (event: PointerEvent) => { const box = event.currentTarget.getBoundingClientRect(); return Math.max(0, Math.min(1, (event.clientX - box.left) / box.width)) * length; };
  const loud = useRef<{ from: unknown; sizes: Float32Array } | null>(null), drawn = useRef<unknown[]>([]);
  useFrames(() => {
    const at = aimed.current ?? timeNow(), text = `${clock(at)} / ${clock(length)}`, note = songNow(now.notes, at)?.text ?? song?.artist ?? "", box = canvas.current;
    if (time.current && time.current.textContent !== text) time.current.textContent = text;
    if (line.current && line.current.textContent !== note) line.current.textContent = note;
    const ratio = Math.min(2, devicePixelRatio || 1), width = box?.clientWidth ?? 0, height = box?.clientHeight ?? 0;
    if (!box || !width || !height) return;
    if (box.width !== Math.round(width * ratio) || box.height !== Math.round(height * ratio)) { box.width = Math.round(width * ratio); box.height = Math.round(height * ratio); }
    // Paused, every frame would be the same. A new size empties the canvas.
    const frame = [at, box.width, box.height, width, height, JSON.stringify(now.songs?.map(({ hue }) => hue)), now.loud?.length];
    if (frame.every((value, i) => value === drawn.current[i])) return;
    drawn.current = frame;
    const count = Math.floor(width / 4), key = `${now.id} ${length} ${now.loud?.length} ${count}`, context = box.getContext("2d")!;
    if (loud.current?.from !== key) {
      const sizes = new Float32Array(count), all = now.loud ?? [];
      for (let i = 0; i < all.length; i++) { const n = Math.min(count - 1, Math.floor(i / all.length * count)); sizes[n] = Math.max(sizes[n]!, all[i]!); }
      loud.current = { from: key, sizes };
    }
    context.setTransform(ratio, 0, 0, ratio, 0, 0);
    context.clearRect(0, 0, width, height);
    for (let n = 0; n < count; n++) {
      const here = n / count * length, hue = songNow(now.songs, here)?.hue ?? 150, size = Math.max(2, loud.current.sizes[n]! * height);
      context.fillStyle = here <= at ? color(hue, 66) : color(hue, 50, 0.4);
      context.fillRect(n * 4, (height - size) / 2, 2.5, size);
    }
  });
  useEffect(() => {
    const timer = window.setInterval(() => { if (songNow(now.songs, timeNow())?.id !== song?.id) redraw(); }, 500);
    return () => window.clearInterval(timer);
  }, [now, song?.id]);
  useEffect(() => {
    let clicked = false;
    const pointer = () => { clicked = true; };
    // Before the player's own keys, which would start the paused song.
    const key = (event: KeyboardEvent) => {
      if (event.key === "Tab") clicked = false;
      if (event.defaultPrevented || overlayOpen()) return;
      const asked = playerKey(event, keyFocus(event.target, clicked));
      if (!asked || asked === "like") return;
      event.preventDefault(); event.stopImmediatePropagation();
      const state = apps.get().playing?.now, volume = state?.volume ?? 1;
      if (asked === "toggle") { if (!event.repeat) apps.act({ do: "toggle" }); } else if (asked === "next" || asked === "previous") apps.act({ do: asked });
      else if (asked === "forward" || asked === "back") apps.act({ do: "seek", at: Math.max(0, timeNow() + (asked === "forward" ? 10 : -10)) });
      else if (asked === "louder" || asked === "quieter") apps.act({ do: "volume", to: Math.max(0, Math.min(1.25, volume + (asked === "louder" ? 0.1 : -0.1))) });
      else if (asked === "mute") apps.act({ do: "mute", on: !state?.muted });
    };
    window.addEventListener("pointerdown", pointer, true); window.addEventListener("keydown", key, true);
    return () => { window.removeEventListener("pointerdown", pointer, true); window.removeEventListener("keydown", key, true); };
  }, []);
  useEffect(() => {
    if (!("mediaSession" in navigator)) return;
    navigator.mediaSession.metadata = new MediaMetadata({ title: song?.title ?? now.title, artist: song?.artist ?? "", album: now.title, artwork: song?.art ? [{ src: new URL(artworkUrl(song.id), location.href).href }] : [] });
    navigator.mediaSession.playbackState = now.playing ? "playing" : "paused";
  });
  const at = timeNow(), seek = (to: number) => apps.act({ do: "seek", at: Math.max(0, Math.min(length, to)) });
  return <section aria-label={`${name} player`} className="player-dock relative grid min-h-20 md:col-span-2 grid-cols-[minmax(0,1fr)_auto] items-center gap-3 border-t border-line/60 bg-bg px-3 sm:gap-6 sm:px-5 lg:grid-cols-[minmax(0,18rem)_minmax(0,1fr)_auto]">
    <div className="flex min-w-0 items-center gap-3"><Artwork track={{ artworkUrl: song?.art ? artworkUrl(song.id) : "" }} className="size-12 rounded-full!" />
      <span className="min-w-0"><Link href={href} className="block truncate text-sm font-bold hover:underline">{now.title}</Link><span ref={line} className="block truncate text-xs text-muted" /></span>
      {song && <LikeButton target={{ trackId: song.id }} title={song.title} size="sm" />}</div>
    <div className="flex min-w-0 items-center gap-2 sm:gap-3 max-lg:justify-end">
      <Transport label="Previous" onClick={() => apps.act({ do: "previous" })}><SkipBack className="fill-current" /></Transport>
      <button type="button" aria-label={now.playing ? "Pause" : "Play"} onClick={() => apps.act({ do: "toggle" })} className="grid size-11 shrink-0 place-items-center rounded-full bg-fg text-bg hover:scale-105">{now.playing ? <Pause className="size-5 fill-current" aria-hidden /> : <Play className="size-5 translate-x-px fill-current" aria-hidden />}</button>
      <Transport label="Next" onClick={() => apps.act({ do: "next" })}><SkipForward className="fill-current" /></Transport>
      <canvas ref={canvas} role="slider" tabIndex={0} aria-label={`Seek in ${now.title}`} aria-valuemin={0} aria-valuemax={Math.round(length)} aria-valuenow={Math.round(at)} aria-valuetext={clock(at)} className="hidden h-11 min-w-0 flex-1 cursor-pointer lg:block"
        onKeyDown={(event) => { const by = event.key === "ArrowRight" ? 10 : event.key === "ArrowLeft" ? -10 : 0; if (by) { event.preventDefault(); seek(timeNow() + by); } }}
        onPointerDown={(event) => { event.currentTarget.setPointerCapture(event.pointerId); aimed.current = place(event); }}
        onPointerMove={(event) => { if (aimed.current !== null) aimed.current = place(event); }}
        onPointerUp={(event) => { if (aimed.current !== null) { aimed.current = null; seek(place(event)); if (!now.playing) apps.act({ do: "play" }); } }} onPointerCancel={() => { aimed.current = null; }} />
      <span ref={time} className="hidden w-24 shrink-0 text-xs text-muted tabular lg:block" />
    </div>
    <div className="flex items-center gap-1 max-lg:hidden"><Volume2 className="size-5 text-muted" aria-hidden />
      <input type="range" aria-label="Volume" min="0" max="1" step="0.01" value={loudness} onChange={(event) => { const to = Number(event.target.value); setAimedVolume(to); apps.act({ do: "volume", to }); }} style={{ "--seek-progress": `${loudness * 100}%` } as React.CSSProperties} className="player-seek player-volume h-8 w-24" />
      <button type="button" aria-label={`Close ${name}`} title={`Close ${name}`} onClick={() => apps.act({ do: "close" })} className="grid size-11 place-items-center rounded-full text-muted hover:bg-hover hover:text-fg"><X className="size-5" aria-hidden /></button></div>
    <button type="button" aria-label={`Close ${name}`} onClick={() => apps.act({ do: "close" })} className="absolute -top-3 right-2 grid size-7 place-items-center rounded-full bg-elevated text-muted ring-1 ring-line lg:hidden"><X className="size-4" aria-hidden /></button>
  </section>;
}
