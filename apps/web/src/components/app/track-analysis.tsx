"use client";
import { useEffect, useState } from "react";
import { originOf } from "@mint/client/plugins";
import { alsoOf, describedOf } from "@mint/client/plugin-links";
import { playerAnalysisSchema, type PlayerAnalysis as Analysis } from "@/lib/player-analysis";
import { OriginDetails } from "./song-origin";

type Info = { codec?: string; existingCodec?: string; year?: number; source?: string; origin?: unknown; described?: unknown; also?: unknown };
type Result = { analysis: Analysis | null; info: Info | null; status: string };

const pct = (value: number) => `${Math.round(Math.max(0, Math.min(1, value)) * 100)}%`;
const clock = (sec: number) => `${Math.floor(sec / 60)}:${String(Math.floor(sec % 60)).padStart(2, "0")}`;
const label = (value: string) => value.replace(/-/g, " ");

function useRecording(id: string) {
  const [result, setResult] = useState<Result>({ analysis: null, info: null, status: "Listening closely…" });
  useEffect(() => {
    const abort = new AbortController();
    void Promise.all([
      fetch(`/api/player/analysis/${id}`, { cache: "no-store", signal: abort.signal }),
      fetch(`/api/player/info/${id}`, { cache: "no-store", signal: abort.signal }),
    ]).then(async ([analysis, info]) => {
      if (!analysis.ok || !info.ok) throw new Error("Track information is unavailable right now. Close and reopen to retry.");
      const [body, metadata] = await Promise.all([analysis.json(), info.json()]);
      if (abort.signal.aborted) return;
      const parsed = body.result ? playerAnalysisSchema.safeParse(body.result) : null;
      setResult({
        analysis: parsed?.success ? parsed.data : null, info: metadata.track ?? null,
        status: parsed?.success ? "" : body.result ? "This analysis could not be read." : body.status === "pending" || body.status === "running"
          ? "Mint is analyzing this song now. Check back in a moment." : "This song hasn’t been analyzed yet.",
      });
    }).catch((error: unknown) => {
      if (!abort.signal.aborted) setResult({ analysis: null, info: null, status: error instanceof Error ? error.message : "Track information unavailable." });
    });
    return () => abort.abort();
  }, [id]);
  return result;
}

function Bar({ name, value, hint }: { name: string; value: number; hint?: string }) {
  return <div title={hint}>
    <div className="flex items-baseline justify-between text-xs"><span className="text-muted">{name}</span><span className="font-semibold tabular-nums">{pct(value)}</span></div>
    <div className="mt-1.5 h-1.5 overflow-hidden rounded-full bg-surface"><div className="h-full rounded-full bg-mint transition-[width] duration-700" style={{ width: pct(value) }} /></div>
  </div>;
}

function Tile({ name, value, sub }: { name: string; value: string; sub?: string }) {
  return <div className="rounded-xl bg-surface/70 p-3">
    <dt className="text-[11px] font-bold uppercase tracking-[.12em] text-muted">{name}</dt>
    <dd className="mt-1.5 text-lg font-semibold tabular-nums tracking-tight">{value}</dd>
    {sub && <dd className="mt-0.5 text-xs text-faint">{sub}</dd>}
  </div>;
}

/** Everything Mint measured about one recording; the waveform follows and seeks the player when this song is playing. */
export function RecordingInsights({ id, timeMs, onSeek }: { id: string; timeMs?: number; onSeek?: (ms: number) => void }) {
  const { analysis, info, status } = useRecording(id);
  const meta = info ? [(info.codec ?? info.existingCodec)?.toString().toUpperCase(), info.year].filter(Boolean).join(" · ") : "";
  const from = info && <OriginDetails origin={originOf(info.origin)} described={describedOf(info.described)} also={alsoOf(info.also)} />;
  if (!analysis) return <div aria-live="polite">{from}<div className="space-y-2 py-6 text-center">
    <p role="status" className="text-sm text-muted">{status}</p>
    {meta && <p className="text-xs text-faint">{meta}</p>}
  </div></div>;
  const full = analysis.version !== 1 ? analysis : null;
  const v3 = analysis.version === 3 ? analysis : null;
  const duration = Math.max(analysis.durationSec, 0.001);
  const progress = timeMs === undefined ? -1 : timeMs / 1000 / duration;
  const attributes: [string, number, string?][] = v3 ? [
    ["Energy", v3.attributes.energy], ["Mood", v3.attributes.valence, "How bright or positive it feels"], ["Danceability", v3.attributes.danceability],
    ["Acoustic", v3.attributes.acousticness], ["Instrumental", v3.attributes.instrumentalness], ["Speechiness", v3.attributes.speechiness], ["Liveness", v3.attributes.liveness],
  ] : full ? [
    ["Danceability", full.classification.danceability], ["Vocal presence", full.classification.voiceInstrumental.vocalPresence],
  ] : [];
  return <div className="space-y-6">
    {from}
    {meta && <p className="text-xs text-faint">{meta}</p>}
    {full && (full.classification.genres.length > 0 || full.classification.moods.length > 0) && <div className="flex flex-wrap gap-1.5" aria-label="Detected genres and moods">
      {full.classification.genres.map((genre) => <span key={`${genre.name}-${genre.subgenre ?? ""}`} className="rounded-full bg-mint/15 px-3 py-1 text-xs font-bold text-mint">{genre.name}{genre.subgenre ? ` · ${genre.subgenre}` : ""}</span>)}
      <span className="rounded-full bg-surface px-3 py-1 text-xs font-semibold capitalize text-fg">{label(full.classification.voiceInstrumental.label)}</span>
      {full.classification.moods.map((mood) => <span key={mood.name} className="rounded-full bg-surface px-3 py-1 text-xs capitalize text-muted">{mood.name}</span>)}
    </div>}
    <div>
      <div className="relative flex h-24 items-end gap-px rounded-xl bg-surface/60 p-2 focus-within:ring-2 focus-within:ring-mint" aria-label="Measured audio waveform">
        {v3?.hook && <span aria-hidden title={`Hook ${clock(v3.hook.startSec)}–${clock(v3.hook.endSec)}`} className="pointer-events-none absolute inset-y-0 rounded bg-mint/15"
          style={{ left: pct(v3.hook.startSec / duration), width: pct((v3.hook.endSec - v3.hook.startSec) / duration) }} />}
        {analysis.waveform.map((value, index) => <span aria-hidden key={index} style={{ height: `${Math.max(5, value * 100)}%` }}
          className={`relative min-w-0 flex-1 rounded-t-sm ${progress >= 0 && index / analysis.waveform.length <= progress ? "bg-mint" : "bg-faint/70"}`} />)}
        {full && full.structure.introEndSec > 0.2 && <span aria-hidden title={`Intro ends ${clock(full.structure.introEndSec)}`} className="pointer-events-none absolute inset-y-1 w-px bg-fg/50" style={{ left: pct(full.structure.introEndSec / duration) }} />}
        {full && full.structure.outroStartSec < duration - 0.2 && <span aria-hidden title={`Outro starts ${clock(full.structure.outroStartSec)}`} className="pointer-events-none absolute inset-y-1 w-px bg-fg/50" style={{ left: pct(full.structure.outroStartSec / duration) }} />}
        {onSeek && <input aria-label="Waveform seek" type="range" min="0" max={Math.round(duration * 1000)} value={Math.min(timeMs ?? 0, Math.round(duration * 1000))}
          onChange={(event) => onSeek(Number(event.target.value))} className="absolute inset-0 h-full w-full cursor-pointer opacity-0" />}
      </div>
      <div className="mt-1.5 flex justify-between text-[11px] tabular-nums text-faint"><span>0:00</span>
        {v3?.hook && <span className="text-mint">Hook {clock(v3.hook.startSec)}</span>}<span>{clock(duration)}</span></div>
    </div>
    <dl className="grid grid-cols-2 gap-2 sm:grid-cols-3">
      <Tile name="Tempo" value={analysis.tempo.bpm ? `${Math.round(analysis.tempo.bpm)} BPM` : "Uncertain"}
        sub={`${pct(analysis.tempo.confidence)} sure${full && full.tempo.bpm ? ` · ${pct(full.tempo.tempoStability)} steady` : ""}`} />
      <Tile name="Key" value={analysis.key.name ?? "Uncertain"} sub={`${full?.key.camelot ? `${full.key.camelot} · ` : ""}${pct(analysis.key.confidence)} sure`} />
      <Tile name="Loudness" value={analysis.integratedLufs !== null ? `${analysis.integratedLufs.toFixed(1)} LUFS` : "—"} sub={full?.lraLu != null ? `${full.lraLu.toFixed(1)} LU range` : undefined} />
      <Tile name="True peak" value={analysis.truePeakDbtp !== null ? `${analysis.truePeakDbtp.toFixed(1)} dBTP` : "—"} />
      {full?.crestFactorDb != null && <Tile name="Punch" value={`${full.crestFactorDb.toFixed(1)} dB`} sub="crest factor" />}
      {v3 && <Tile name="Time signature" value={`${v3.rhythm.beatsPerBar}/4`} sub={`${v3.rhythm.downbeats.length} bars`} />}
    </dl>
    {attributes.length > 0 && <div><h4 className="mb-3 text-xs font-bold uppercase tracking-[.12em] text-muted">Character</h4>
      <div className="grid gap-x-6 gap-y-3 sm:grid-cols-2">{attributes.map(([name, value, hint]) => <Bar key={name} name={name} value={value} hint={hint} />)}</div></div>}
    {v3 && v3.sections.length > 0 && <div><h4 className="mb-3 text-xs font-bold uppercase tracking-[.12em] text-muted">Structure</h4>
      <div className="flex h-9 gap-px overflow-hidden rounded-lg" role="list" aria-label="Song sections">
        {v3.sections.map((section) => <button key={`${section.label}-${section.startSec}`} role="listitem" type="button" disabled={!onSeek}
          onClick={() => onSeek?.(Math.round(section.startSec * 1000))} title={`${section.label} · ${clock(section.startSec)}–${clock(section.endSec)}`}
          className="grid min-w-0 place-items-center bg-mint text-xs font-bold text-mint-ink hover:brightness-110 disabled:cursor-default"
          style={{ flexGrow: Math.max(0.5, section.endSec - section.startSec), opacity: 0.35 + section.energy * 0.65 }}>{section.label}</button>)}
      </div><p className="mt-1.5 text-[11px] text-faint">Brighter sections are higher energy.</p></div>}
    <p className="text-xs leading-relaxed text-faint">Measured by {analysis.algorithm}. Tempo, key and character are acoustic estimates. Analysis v{analysis.version} · {new Date(analysis.measuredAt).toLocaleDateString()}.</p>
  </div>;
}
