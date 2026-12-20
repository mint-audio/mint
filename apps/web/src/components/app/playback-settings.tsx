"use client";

import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { createPortal } from "react-dom";
import { AudioLines, ChevronDown, Gauge, RotateCcw, Settings2, Shuffle, SlidersHorizontal, Volume2, Waves } from "lucide-react";
import { defaultDsp, eqPresets, type DspSettings, type PlayerCommand, type PlayerState } from "@/lib/player-protocol";
import { bandCurve, bandGain, BANDS, bandX, bandY, FADE_MODES, NORMALIZE_MODES, SHUFFLE_MODES, SOUND, SPEEDS, VOLUME_LEVELS } from "@mint/client/sound";
import { getSaveHistory, getShuffleMode, getSound, setSound, subscribeSound, setSaveHistory, setShuffleMode, subscribeSaveHistory, subscribeShuffleMode, type ShuffleMode } from "@/lib/shuffle-mode";
import { Switch } from "../ui/interactive";
import Link from "@/browser/link";
import { useBilling } from "@/browser/billing";

const noopSubscribe = () => () => {};
const focus = "focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-action";
const card = "rounded-2xl border border-line/50 bg-bg/50 p-5 sm:p-6";

function Section({ icon, title, description, action, children }: { icon: React.ReactNode; title: string; description?: string; action?: React.ReactNode; children: React.ReactNode }) {
  return <section className={card}>
    <header className="mb-4 flex items-start gap-3">
      <span className="grid size-10 shrink-0 place-items-center rounded-xl bg-action/15 text-action">{icon}</span>
      <div className="min-w-0 flex-1"><h3 className="text-lg font-bold tracking-tight">{title}</h3>{description && <p className="mt-0.5 text-sm text-muted">{description}</p>}</div>
      {action}
    </header>
    <div className="divide-y divide-line/40">{children}</div>
  </section>;
}

function Row({ label, hint, children, stacked = false }: { label: string; hint?: string; children: React.ReactNode; stacked?: boolean }) {
  return <div className={`py-3.5 first:pt-0 last:pb-0 ${stacked ? "space-y-3" : "flex items-center justify-between gap-4"}`}>
    <div className="min-w-0"><p className="text-sm font-semibold">{label}</p>{hint && <p className="mt-0.5 max-w-prose text-xs leading-relaxed text-muted">{hint}</p>}</div>
    <div className={stacked ? "" : "shrink-0"}>{children}</div>
  </div>;
}

function Segmented<T extends string>({ value, options, onChange, label, disabled }: {
  value: T | null; options: readonly { id: T; label: string }[]; onChange: (value: T) => void; label: string; disabled?: boolean;
}) {
  return <div role="radiogroup" aria-label={label} className="inline-flex flex-wrap gap-1 rounded-full bg-elevated p-1">
    {options.map((option) => <button key={option.id} type="button" role="radio" aria-checked={value === option.id} disabled={disabled} onClick={() => onChange(option.id)}
      className={`min-h-9 rounded-full px-4 text-sm font-semibold transition-colors disabled:opacity-40 ${focus} ${value === option.id ? "bg-action text-action-ink shadow" : "text-muted hover:text-fg"}`}>{option.label}</button>)}
  </div>;
}

function Slider({ label, value, min, max, step, onChange, display, disabled }: {
  label: string; value: number; min: number; max: number; step: number; onChange: (value: number) => void; display: string; disabled?: boolean;
}) {
  return <div className="flex w-full items-center gap-3 sm:w-72">
    <input aria-label={label} type="range" min={min} max={max} step={step} value={value} disabled={disabled} onChange={(event) => onChange(Number(event.target.value))}
      className="h-6 min-w-0 flex-1 accent-action disabled:opacity-40" />
    <span className="w-16 shrink-0 text-right text-sm tabular-nums text-muted">{display}</span>
  </div>;
}

/** A visual equalizer: drag any point, or focus it and use the arrow keys. */
function EqualizerGraph({ bands, active, onChange }: { bands: number[]; active: boolean; onChange: (bands: number[]) => void }) {
  const area = useRef<HTMLDivElement>(null);
  const dragging = useRef<number | null>(null);
  const set = (index: number, gain: number) => onChange(bands.map((value, i) => i === index ? bandGain(gain) : value));
  const move = (index: number, clientY: number) => {
    const rect = area.current?.getBoundingClientRect();
    if (rect && rect.height) set(index, 12 - (clientY - rect.top) / rect.height * 24);
  };
  const curve = bandCurve(bands);
  return <div className={`transition-opacity ${active ? "" : "opacity-60"}`}>
    <div className="flex gap-3">
      <div className="flex w-10 shrink-0 flex-col justify-between py-0 text-right text-[11px] font-semibold tabular-nums text-faint" aria-hidden>
        <span>+12 dB</span><span>0</span><span>−12 dB</span>
      </div>
      <div ref={area} className="relative h-56 min-w-0 flex-1 touch-none select-none sm:h-64">
        <svg viewBox="0 0 1000 100" preserveAspectRatio="none" className="absolute inset-0 size-full overflow-visible" aria-hidden>
          <defs><linearGradient id="eq-fill" x1="0" x2="0" y1="0" y2="1">
            <stop offset="0%" stopColor="var(--color-mint)" stopOpacity=".55" /><stop offset="100%" stopColor="var(--color-mint)" stopOpacity=".02" />
          </linearGradient></defs>
          {bands.map((_, index) => <line key={index} x1={bandX(index)} x2={bandX(index)} y1="0" y2="100" stroke="currentColor" className="text-line" strokeOpacity=".5" vectorEffect="non-scaling-stroke" />)}
          {[25, 75].map((y) => <line key={y} x1="0" x2="1000" y1={y} y2={y} stroke="currentColor" className="text-line" strokeOpacity=".4" strokeDasharray="4 6" vectorEffect="non-scaling-stroke" />)}
          <line x1="0" x2="1000" y1="50" y2="50" stroke="currentColor" className="text-muted" strokeOpacity=".5" vectorEffect="non-scaling-stroke" />
          <path d={`${curve} L 1000 100 L 0 100 Z`} fill="url(#eq-fill)" />
          <path d={curve} fill="none" stroke="var(--color-mint)" strokeWidth="3" strokeLinejoin="round" vectorEffect="non-scaling-stroke" />
        </svg>
        {bands.map((gain, index) => <button key={index} type="button" role="slider" aria-label={`${BANDS[index]} Hz`} aria-orientation="vertical"
          aria-valuemin={-12} aria-valuemax={12} aria-valuenow={gain} aria-valuetext={`${gain > 0 ? "+" : ""}${gain} dB`}
          style={{ left: `${bandX(index) / 10}%`, top: `${bandY(gain)}%` }}
          onPointerDown={(event) => { dragging.current = index; event.currentTarget.setPointerCapture(event.pointerId); move(index, event.clientY); }}
          onPointerMove={(event) => { if (dragging.current === index) move(index, event.clientY); }}
          onPointerUp={() => { dragging.current = null; }} onPointerCancel={() => { dragging.current = null; }}
          onKeyDown={(event) => {
            const step = event.shiftKey ? 3 : .5;
            if (event.key === "ArrowUp" || event.key === "ArrowRight") { event.preventDefault(); set(index, gain + step); }
            else if (event.key === "ArrowDown" || event.key === "ArrowLeft") { event.preventDefault(); set(index, gain - step); }
            else if (event.key === "Home") { event.preventDefault(); set(index, 12); }
            else if (event.key === "End") { event.preventDefault(); set(index, -12); }
          }}
          className={`group absolute z-10 grid size-11 -translate-x-1/2 -translate-y-1/2 cursor-grab place-items-center rounded-full active:cursor-grabbing ${focus}`}>
          <span className="size-3.5 rounded-full bg-white shadow-md ring-2 ring-action/60 transition-transform group-hover:scale-125 group-active:scale-150" />
          <span className="pointer-events-none absolute -top-7 rounded-md bg-elevated px-1.5 py-0.5 text-[11px] font-semibold tabular-nums opacity-0 shadow transition-opacity group-hover:opacity-100 group-focus-visible:opacity-100 group-active:opacity-100">
            {gain > 0 ? "+" : ""}{gain} dB</span>
        </button>)}
      </div>
    </div>
    <div className="mt-2 flex gap-3" aria-hidden>
      <span className="w-10 shrink-0" />
      <div className="relative h-5 min-w-0 flex-1 text-[11px] font-semibold text-faint">
        {BANDS.map((label, index) => <span key={label} className="absolute -translate-x-1/2" style={{ left: `${bandX(index) / 10}%` }}>{label}</span>)}
      </div>
    </div>
    <p className="mt-1 text-center text-[11px] text-faint">Hz · drag a point, or use the arrow keys when it is focused</p>
  </div>;
}

type Status = "idle" | "saving" | "saved" | "error";

/** Playback and sound settings. Sound changes apply as you make them and are remembered on this device. */
export function PlaybackSettingsPanel({ state, command }: { state: Omit<PlayerState, "time">; command: (command: PlayerCommand) => Promise<boolean> }) {
  const settings = state.dsp ?? defaultDsp;
  const shuffleMode = useSyncExternalStore(subscribeShuffleMode, getShuffleMode, () => "spread" as ShuffleMode);
  const sound = useSyncExternalStore(subscribeSound, getSound, () => "best" as const);
  const best = useBilling().billing?.quality ?? "best";
  const saveHistory = useSyncExternalStore(subscribeSaveHistory, getSaveHistory, () => true);
  const [draft, setDraft] = useState<DspSettings | null>(null);
  const [status, setStatus] = useState<Status>("idle");
  const slot = useSyncExternalStore(noopSubscribe, () => document.getElementById("settings-heading-action"), () => null);
  const current = draft ?? settings;
  const version = useRef(0);
  const timer = useRef<number | undefined>(undefined);
  const pending = useRef<DspSettings | null>(null);
  const commandRef = useRef(command);
  useEffect(() => { commandRef.current = command; });

  const flush = useCallback(async () => {
    const next = pending.current;
    if (!next) return;
    pending.current = null;
    const mine = ++version.current;
    setStatus("saving");
    const ok = await commandRef.current({ action: "dsp", settings: next });
    if (mine !== version.current) return;
    if (ok) { setDraft(null); setStatus("saved"); } else setStatus("error");
  }, []);
  const update = useCallback((patch: Partial<DspSettings>) => {
    const next = { ...(pending.current ?? draft ?? settings), ...patch };
    pending.current = next;
    setDraft(next);
    setStatus("saving");
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => void flush(), 250);
  }, [draft, settings, flush]);
  // Leaving the page must not drop a change that was still waiting to be applied.
  useEffect(() => () => { window.clearTimeout(timer.current); void flush(); }, [flush]);
  useEffect(() => {
    if (status !== "saved") return;
    const hide = window.setTimeout(() => setStatus("idle"), 2500);
    return () => window.clearTimeout(hide);
  }, [status]);

  const presetName = Object.keys(eqPresets).find((key) => JSON.stringify(eqPresets[key]) === JSON.stringify(current.bands)) ?? null;
  const level = VOLUME_LEVELS.find((item) => item.lufs === current.targetLufs)?.id ?? null;
  // No overlap sounds the same as no transition.
  const fade = current.crossfade ? current.fadeMode : "off";
  const resetAll = () => {
    window.clearTimeout(timer.current);
    pending.current = { ...defaultDsp, bands: [...defaultDsp.bands] };
    setDraft(pending.current);
    void flush();
    void command({ action: "speed", value: 1 });
  };

  return <div className="space-y-4">
    {slot && createPortal(<button type="button" onClick={resetAll} disabled={!state.dspAvailable}
      className={`inline-flex min-h-9 items-center gap-1.5 rounded-full px-3 text-xs font-semibold text-muted hover:bg-elevated hover:text-fg disabled:opacity-40 ${focus}`}><RotateCcw className="size-3.5" aria-hidden />Reset sound</button>, slot)}
    {status === "error" && <p role="alert" className="text-sm text-danger">Sound settings were not applied. Your changes are still here; try again.</p>}

    <Section icon={<Shuffle className="size-5" aria-hidden />} title="Shuffle" description="How your songs are mixed.">
      <Row label={SOUND.shuffleMode.title} stacked hint={shuffleMode === "spread"
        ? "Spreads artists out and plays songs you heard recently later, so you hear fewer repeats. Applies the next time you shuffle."
        : "Picks songs completely at random, so the same artist or song can come up close together."}>
        <Segmented label="Shuffle style" value={shuffleMode} options={SHUFFLE_MODES} onChange={setShuffleMode} />
      </Row>
    </Section>

    <Section icon={<Gauge className="size-5" aria-hidden />} title="Listening" description="On this device.">
      <Row label={SOUND.speed.title} stacked hint={SOUND.speed.detail}>
        <Segmented label={SOUND.speed.title} value={String(state.speed ?? 1)} options={SPEEDS.map((speed) => ({ id: String(speed), label: `${speed}×` }))}
          onChange={(speed) => void command({ action: "speed", value: Number(speed) })} />
      </Row>
      <Row label={SOUND.history.title} hint={SOUND.history.detail}>
        <Switch label={SOUND.history.title} checked={saveHistory} onCheckedChange={setSaveHistory} />
      </Row>
    </Section>

    {!state.dspAvailable && <p role="status" className={`${card} text-sm text-muted`}>Sound processing is not supported by this browser. Standard playback is still available.</p>}

    {state.dspAvailable && <>
      <Section icon={<Waves className="size-5" aria-hidden />} title="Transitions" description="How one song flows into the next.">
        <Row label={SOUND.fadeMode.title} stacked hint={fade === "off" ? "Songs follow each other without a pause, with their original start and end."
          : fade === "fixed" ? "Songs overlap with a simple fade for the length you choose below."
          : "Fades follow the beat, key and loudness contour of both songs, with measured silence trimmed."}>
          <Segmented label="Transition style" value={fade}
            options={FADE_MODES}
            onChange={(fadeMode) => update({ fadeMode, crossfade: fadeMode !== "off" && current.crossfade === 0 ? 6 : current.crossfade })} />
        </Row>
        {fade !== "off" && <>
          <Row label={SOUND.crossfade.title} hint={SOUND.crossfade.detail}>
            <Slider label="Crossfade seconds" min={1} max={12} step={1} value={current.crossfade} display={`${current.crossfade} s`} onChange={(crossfade) => update({ crossfade })} />
          </Row>
          <Row label={SOUND.albumSafe.title} hint={SOUND.albumSafe.detail}>
            <Switch label="Keep albums gapless" checked={current.albumSafe} onCheckedChange={(albumSafe) => update({ albumSafe })} />
          </Row>
        </>}
      </Section>

      <Section icon={<Volume2 className="size-5" aria-hidden />} title="Loudness" description="Keep every song at a comfortable level.">
        <Row label={SOUND.normalize.title} hint={`${SOUND.normalize.detail}. Songs Mint hasn’t measured yet stay as they are.`}>
          <Switch label="Even volume" checked={current.normalize} onCheckedChange={(normalize) => update({ normalize })} />
        </Row>
        <Row label={SOUND.targetLufs.title} hint={SOUND.targetLufs.detail}>
          <Segmented label="Volume level" value={level} disabled={!current.normalize} options={VOLUME_LEVELS} onChange={(id) => update({ targetLufs: VOLUME_LEVELS.find((item) => item.id === id)!.lufs })} />
        </Row>
        <Row label={SOUND.mono.title} hint={SOUND.mono.detail}>
          <Switch label="Mono audio" checked={current.mono} onCheckedChange={(mono) => update({ mono })} />
        </Row>
      </Section>

      <Section icon={<SlidersHorizontal className="size-5" aria-hidden />} title={SOUND.bands.title} description={SOUND.bands.detail}
        action={<Switch label="Equalizer" checked={current.enabled} onCheckedChange={(enabled) => update({ enabled })} />}>
        <div className="space-y-5 pb-1">
          <div className="flex flex-wrap items-center gap-2" role="group" aria-label="Equalizer presets">
            {Object.keys(eqPresets).map((name) => <button key={name} type="button" aria-pressed={presetName === name && current.enabled}
              onClick={() => update({ bands: [...eqPresets[name]!], enabled: true })}
              className={`min-h-9 rounded-full px-3.5 text-sm font-semibold transition-colors ${focus} ${presetName === name && current.enabled ? "bg-action text-action-ink" : "bg-elevated text-muted hover:text-fg"}`}>{name}</button>)}
            {!presetName && <span className="rounded-full bg-action/15 px-3.5 py-1.5 text-sm font-semibold text-action">Custom</span>}
          </div>
          <EqualizerGraph bands={current.bands} active={current.enabled} onChange={(bands) => update({ bands, enabled: true })} />
        </div>
      </Section>

      <details className={`${card} group`}>
        <summary className={`flex cursor-pointer list-none items-center gap-3 rounded-md [&::-webkit-details-marker]:hidden ${focus}`}>
          <span className="grid size-10 shrink-0 place-items-center rounded-xl bg-action/15 text-action"><Settings2 className="size-5" aria-hidden /></span>
          <h3 className="min-w-0 flex-1 text-lg font-bold tracking-tight">Advanced</h3>
          <ChevronDown className="size-5 shrink-0 text-muted transition-transform group-open:rotate-180 motion-reduce:transition-none" aria-hidden />
        </summary>
        <div className="mt-4 divide-y divide-line/40">
          <Row label={SOUND.loudnessContour.title} hint={SOUND.loudnessContour.detail}>
            <Switch label="Fuller bass and treble" checked={current.loudnessContour} onCheckedChange={(loudnessContour) => update({ loudnessContour })} />
          </Row>
          <Row label={SOUND.compressor.title} hint={SOUND.compressor.detail}>
            <Switch label="Compress loud parts" checked={current.compressor} onCheckedChange={(compressor) => update({ compressor })} />
          </Row>
          <Row label={SOUND.limiter.title} hint={SOUND.limiter.detail}>
            <Switch label="Prevent clipping" checked={current.limiter} onCheckedChange={(limiter) => update({ limiter })} />
          </Row>
          {current.enabled && <Row label={SOUND.preamp.title} hint={SOUND.preamp.detail}>
            <Slider label="Equalizer headroom" min={-18} max={0} step={.5} value={current.preamp} display={`${current.preamp} dB`} onChange={(preamp) => update({ preamp })} />
          </Row>}
          {current.normalize && <>
            <Row label={SOUND.normalizeMode.title} stacked hint={current.normalizeMode === "auto" ? "Keeps an album’s quiet and loud songs when you play it in order, and evens out everything else." : current.normalizeMode === "track" ? "Every song is equally loud." : "Keeps an album’s quiet and loud songs."}>
              <Segmented label="Even volume by" value={current.normalizeMode} options={NORMALIZE_MODES} onChange={(normalizeMode) => update({ normalizeMode })} />
            </Row>
          </>}
        </div>
      </details>
    </>}

    <Section icon={<AudioLines className="size-5" aria-hidden />} title="Audio quality" description="Choose how songs are streamed to this browser.">
      <Row label="Sound" stacked hint={sound === "best" ? best === "best" ? "The song exactly as it is in the library." : "As good as your plan allows." : sound === "small" ? "Uses the least data. Good for a slow connection." : "Sounds close to the original and uses much less data."}>
        <Segmented label="Sound" value={best === "small" ? "small" : best === "standard" && sound === "best" ? "standard" : sound} options={([{ id: "small", label: "Data saver" }, { id: "standard", label: "Standard" }, { id: "best", label: "Best" }] as const).slice(0, best === "small" ? 1 : best === "standard" ? 2 : 3)} onChange={setSound} />
        {best !== "best" && <Link href="/app/plan" className="mt-3 block text-sm font-semibold text-action hover:underline">Hear it better with another plan</Link>}
      </Row>
      <Row label="Format" stacked hint={(state.playbackFormat ?? "original") === "original" ? "Original audio is streamed unchanged."
        : "Compatibility mode makes a private 192 kbps MP3 copy for devices that can’t play the original. The first play can take up to two minutes."}>
        <Segmented label="Audio format" value={state.playbackFormat ?? "original"} options={[{ id: "original", label: "Original" }, { id: "mp3", label: "MP3 compatibility" }] as const}
          onChange={(format) => void command({ action: "format", format })} />
      </Row>
    </Section>

  </div>;
}
