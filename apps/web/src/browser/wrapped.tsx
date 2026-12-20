"use client";

import { pictureUrl } from "@mint/client/picture";
import * as React from "react";
import { createPortal } from "react-dom";
import { ChevronLeft, ChevronRight, Download, Gift, ListMusic, Pause, Play, Share2, Volume2, VolumeX, X } from "lucide-react";
import { usePlayer } from "@/components/app/player";
import { useToast } from "@/components/ui/toast";
import { saveFile } from "@/lib/save-file";
import Link from "./link";
import { navigate } from "./navigation";
import { fetchWrapped } from "./wrapped-api";
import { buildSlides, freshWrapped, type Slide, type WrappedDelivery } from "@mint/client/wrapped";
import { renderSlide, shareSlides } from "./wrapped-share";
import { WrappedSound } from "./wrapped-sound";

const SLIDE_MS = 7000;
const control = "grid size-11 place-items-center rounded-full bg-black/30 text-white backdrop-blur transition hover:bg-black/50 active:scale-95 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-white";

/** Opens the latest Wrapped. Home shows it while it is new, "Your listening" always. */
export function WrappedBanner({ always = false }: { always?: boolean }) {
  const [wrapped, setWrapped] = React.useState<WrappedDelivery | null>(null);
  React.useEffect(() => {
    let live = true;
    fetchWrapped().then((value) => { if (live) setWrapped(value && (always || freshWrapped(value)) ? value : null); }, () => undefined);
    return () => { live = false; };
  }, [always]);
  if (!wrapped) return null;
  return <Link href="/app/wrapped" className="wrapped-banner relative mb-6 flex min-h-24 items-center gap-4 overflow-hidden rounded-3xl bg-gradient-to-br from-[#3b0f6b] via-[#b14cff] to-[#ff7a1a] p-5 text-white shadow-floating transition hover:brightness-110 active:scale-[.99] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-white">
    <Gift aria-hidden className="size-9 shrink-0" />
    <span className="min-w-0">
      <span className="block text-xl font-black tracking-tight">Your {wrapped.year} Wrapped is ready</span>
      <span className="block text-sm font-medium text-white/85">See how you listened and share it.</span>
    </span>
    <ChevronRight aria-hidden className="ml-auto size-6 shrink-0" />
  </Link>;
}

export function BrowserWrapped() {
  const [state, setState] = React.useState<{ loading: boolean; wrapped: WrappedDelivery | null; error: string }>({ loading: true, wrapped: null, error: "" });
  React.useEffect(() => {
    let live = true;
    fetchWrapped().then(
      (wrapped) => { if (live) setState({ loading: false, wrapped, error: "" }); },
      (failure: unknown) => { if (live) setState({ loading: false, wrapped: null, error: failure instanceof Error ? failure.message : "Wrapped couldn’t be loaded." }); },
    );
    return () => { live = false; };
  }, []);
  if (state.loading) return <div className="py-16 text-center text-muted" role="status">Loading your Wrapped…</div>;
  if (state.error) return <p role="alert" className="py-10 text-warn">{state.error}</p>;
  if (!state.wrapped) return <section className="mx-auto max-w-md py-16 text-center">
    <Gift aria-hidden className="mx-auto size-12 text-muted" />
    <h1 className="mt-4 text-2xl font-bold">Your Wrapped isn’t ready yet</h1>
    <p className="mt-2 text-muted">Mint Wrapped arrives every December 2 and is built from your listening between January 1 and November 15. If you started later, yours appears once you have played 25 songs.</p>
    <Link href="/app/discover/mixes?mode=recap" className="mt-5 inline-flex min-h-11 items-center rounded-full bg-elevated px-5 text-sm font-bold hover:bg-hover focus-visible:outline-2 focus-visible:outline-mint">See your listening so far</Link>
  </section>;
  return <Story wrapped={state.wrapped} />;
}

function SlideFace({ slide, index }: { slide: Slide; index: number }) {
  const { theme } = slide;
  return <div key={`${slide.id}-${index}`} className="wrapped-slide relative flex h-full w-full flex-col justify-center gap-4 overflow-hidden px-8 py-24"
    style={{ background: `linear-gradient(160deg, ${theme.from}, ${theme.to})`, color: theme.ink }}>
    {slide.art ? <img src={pictureUrl(slide.art)} alt="" aria-hidden className="pointer-events-none absolute inset-0 size-full scale-125 object-cover opacity-30 blur-2xl" /> : null}
    <div aria-hidden className="wrapped-glow pointer-events-none absolute -right-24 -top-24 size-96 rounded-full opacity-40 blur-3xl" style={{ background: theme.accent }} />
    {slide.kicker ? <p className={`wrapped-rise text-lg font-bold`} style={{ color: theme.accent }}>{slide.kicker}</p> : null}
    {slide.art ? <img src={pictureUrl(slide.art)} alt="" className="wrapped-rise wrapped-pulse aspect-square w-[min(62cqw,18rem)] rounded-2xl object-cover shadow-2xl" /> : null}
    {slide.big ? <div className={`wrapped-rise`}>
      <p className="text-[clamp(3.5rem,22cqw,7rem)] font-black leading-none tracking-tight">{slide.big}</p>
      {slide.bigLabel ? <p className="mt-2 text-2xl font-bold" style={{ color: theme.accent }}>{slide.bigLabel}</p> : null}
    </div> : null}
    {slide.headline ? <h2 className={`wrapped-rise text-[clamp(2rem,11cqw,3.75rem)] font-black leading-[1.05] tracking-tight [overflow-wrap:anywhere]`}>{slide.headline}</h2> : null}
    {slide.body ? <p className={`wrapped-rise max-w-prose text-lg font-medium opacity-90`}>{slide.body}</p> : null}
    {slide.rows?.length ? <ol className="wrapped-rise mt-2 flex flex-col gap-3">
      {slide.rows.map((row) => <li key={row.rank} className="flex items-center gap-3">
        <span className="w-7 shrink-0 text-2xl font-black" style={{ color: theme.accent }}>{row.rank}</span>
        {row.art ? <img src={pictureUrl(row.art)} alt="" className="size-12 shrink-0 rounded-lg object-cover" /> : null}
        <span className="min-w-0">
          <span className="block truncate text-lg font-bold">{row.title}</span>
          {row.subtitle ? <span className="block truncate text-sm opacity-80">{row.subtitle}</span> : null}
        </span>
      </li>)}
    </ol> : null}
  </div>;
}

function Story({ wrapped }: { wrapped: WrappedDelivery }) {
  const { showToast } = useToast();
  const report = wrapped.data;
  const slides = React.useMemo(() => buildSlides(report), [report]);
  const [index, setIndex] = React.useState(0);
  const [paused, setPaused] = React.useState(false);
  // Holding a slide stops it for that long. Letting go of it isn’t a tap.
  const [held, setHeld] = React.useState(false);
  const pressed = React.useRef(0);
  const stopped = paused || held;
  const tap = (step: number) => { if (performance.now() - pressed.current < 400) go(step); };
  const [busy, setBusy] = React.useState(false);
  const player = usePlayer();
  const sound = React.useMemo(() => new WrappedSound(), []);
  const [muted, setMuted] = React.useState(false);
  const [blocked, setBlocked] = React.useState(false);
  const reduced = React.useMemo(() => window.matchMedia("(prefers-reduced-motion: reduce)").matches, []);
  const last = index === slides.length - 1;
  const close = React.useCallback(() => navigate("/app"), []);
  const go = React.useCallback((step: number) => setIndex((value) => Math.min(slides.length - 1, Math.max(0, value + step))), [slides.length]);

  const playing = player?.state.playing ?? false;
  const command = player?.command;
  // Wrapped owns the sound while it is open, so the regular player stays paused.
  React.useEffect(() => { if (playing) void command?.({ action: "pause" }); }, [playing, command]);
  React.useEffect(() => { sound.onBlocked = () => setBlocked(true); return () => sound.stop(); }, [sound]);
  React.useEffect(() => { sound.play(slides[index]?.audio); }, [sound, slides, index]);
  // The player’s own volume, so turning it up or down here stays that way.
  const volume = player?.state.volume ?? 100;
  React.useEffect(() => { sound.setLevel(muted ? 0 : volume / 100); }, [sound, muted, volume]);
  const unblock = () => { if (blocked) { setBlocked(false); sound.resume(); } };
  React.useEffect(() => { sound.pause(stopped); }, [sound, stopped]);

  React.useEffect(() => {
    if (stopped || last || reduced) return undefined;
    const timer = window.setTimeout(() => go(1), SLIDE_MS);
    return () => window.clearTimeout(timer);
  }, [index, stopped, last, reduced, go]);

  React.useEffect(() => {
    const key = (event: KeyboardEvent) => {
      if (event.target instanceof HTMLInputElement && event.key !== "Escape") return;
      if (event.key === "ArrowRight") go(1);
      else if (event.key === "ArrowLeft") go(-1);
      else if (event.key === "Escape") close();
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [go, close]);

  const share = async (list: Slide[], saving = false) => {
    if (busy) return;
    setBusy(true);
    try {
      const outcome = await shareSlides(list, report);
      if (outcome === "downloaded") showToast(saving ? "Slides saved to your device." : "Saved to your device — ready to post.");
    } catch (failure) {
      showToast(failure instanceof Error ? failure.message : "Couldn’t create the image.");
    } finally { setBusy(false); }
  };
  const saveOne = async () => {
    if (busy) return;
    setBusy(true);
    try {
      const blob = await renderSlide(slides[index]!);
      const file = new File([blob], `mint-wrapped-${report.year}-${index + 1}.png`, { type: "image/png" });
      if (navigator.canShare?.({ files: [file] })) {
        try { await navigator.share({ files: [file] }); return; }
        catch (failure) { if (failure instanceof DOMException && failure.name === "AbortError") return; }
      }
      saveFile(blob, file.name);
    } catch (failure) {
      showToast(failure instanceof Error ? failure.message : "Couldn’t create the image.");
    } finally { setBusy(false); }
  };

  const theme = slides[index]!.theme;
  return createPortal(<div role="dialog" aria-modal="true" aria-label={`Your ${report.year} Wrapped`} className="fixed inset-0 z-[200] flex items-center justify-center gap-6 overflow-hidden bg-black transition-colors duration-700"
    style={{ background: `radial-gradient(120% 90% at 50% 0%, ${theme.to}, ${theme.from} 70%, #000)` }}>
    <button type="button" aria-label="Previous slide" onClick={() => go(-1)} disabled={index === 0} className={`${control} hidden size-14 disabled:opacity-0 lg:grid`}><ChevronLeft aria-hidden className="size-7" /></button>
    <div className="relative h-full w-full [container-type:inline-size] overflow-hidden bg-black lg:aspect-[9/16] lg:h-[min(100dvh-3rem,60rem)] lg:w-auto lg:rounded-[2rem] lg:shadow-[0_30px_90px_rgba(0,0,0,.6)]"
      onPointerDown={() => { pressed.current = performance.now(); setHeld(true); }} onPointerUp={() => setHeld(false)} onPointerCancel={() => setHeld(false)} onPointerLeave={() => setHeld(false)}>
      <SlideFace slide={slides[index]!} index={index} />
      {blocked && !muted ? <button type="button" onClick={(event) => { event.stopPropagation(); setBlocked(false); sound.resume(); }}
        className="absolute inset-x-0 top-24 mx-auto w-fit rounded-full bg-white px-4 py-2 text-sm font-bold text-black shadow-lg">Tap to turn on sound</button> : null}
      <div className="absolute inset-x-3 top-3 flex gap-1" aria-hidden>
        {slides.map((slide, position) => <span key={slide.id} className="h-1 flex-1 overflow-hidden rounded-full bg-white/30">
          <span className={`block h-full bg-white ${position === index && !reduced && !last ? "wrapped-progress" : ""}`}
            style={{ width: position < index || (position === index && (last || reduced)) ? "100%" : position === index ? undefined : "0%", animationPlayState: stopped ? "paused" : "running" }} />
        </span>)}
      </div>
      <button type="button" aria-label="Previous slide" onClick={(event) => event.detail ? tap(-1) : go(-1)} disabled={index === 0} className="absolute inset-y-16 left-0 w-1/3 focus-visible:outline-none" />
      <button type="button" aria-label="Next slide" onClick={(event) => event.detail ? tap(1) : go(1)} disabled={last} className="absolute inset-y-16 right-0 w-1/3 focus-visible:outline-none" />
      <div className="absolute right-3 top-8 flex gap-2">
        {!reduced && !last ? <button type="button" aria-label={paused ? "Resume" : "Pause"} onClick={(event) => { event.stopPropagation(); setPaused((value) => !value); }} className={control}>
          {paused ? <Play aria-hidden className="size-5" /> : <Pause aria-hidden className="size-5" />}</button> : null}
        <div className="flex items-center rounded-full bg-black/30 backdrop-blur" onPointerDown={(event) => event.stopPropagation()}>
          <input type="range" aria-label="Volume" min="0" max="100" value={muted ? 0 : Math.round(volume)} className="ml-4 h-11 w-20 cursor-pointer accent-white sm:w-24"
            onChange={(event) => { setMuted(false); unblock(); void command?.({ action: "volume", value: Number(event.target.value) }); }} />
          <button type="button" aria-label={muted ? "Turn sound on" : "Mute sound"} aria-pressed={muted} onClick={() => { setMuted((value) => !value); unblock(); }}
            className="grid size-11 place-items-center rounded-full text-white hover:bg-black/30 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-white">
            {muted || !volume ? <VolumeX aria-hidden className="size-5" /> : <Volume2 aria-hidden className="size-5" />}</button>
        </div>
        <button type="button" aria-label="Close Wrapped" onClick={close} className={control}><X aria-hidden className="size-5" /></button>
      </div>
      <div className="absolute inset-x-4 bottom-5 flex items-center gap-2" onPointerDown={(event) => event.stopPropagation()}>
        <button type="button" onClick={() => void saveOne()} disabled={busy} className="inline-flex min-h-11 items-center gap-2 rounded-full bg-white px-5 text-sm font-bold text-black transition active:scale-95 disabled:opacity-60 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-white">
          <Share2 aria-hidden className="size-4" />Share slide</button>
        {last ? <>
          <button type="button" aria-label="Save all slides" onClick={() => void share(slides, true)} disabled={busy} className={control}><Download aria-hidden className="size-5" /></button>
          {wrapped.playlistId ? <Link href={`/app/collection/${wrapped.playlistId}`} className="inline-flex min-h-11 items-center gap-2 rounded-full bg-black/40 px-4 text-sm font-bold text-white backdrop-blur focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-white">
            <ListMusic aria-hidden className="size-4" />Playlist</Link> : null}
        </> : null}
      </div>
    </div>
    <button type="button" aria-label="Next slide" onClick={() => go(1)} disabled={last} className={`${control} hidden size-14 disabled:opacity-0 lg:grid`}><ChevronRight aria-hidden className="size-7" /></button>
  </div>, document.body);
}
