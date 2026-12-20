"use client";

import * as React from "react";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import type { BrowserUser } from "./auth-api";
import { AlertTriangle, AudioWaveform, CheckCircle2, Clock, Gauge, ListOrdered, Loader2, RefreshCw, Server, SlidersHorizontal, Waves } from "lucide-react";
import type { AnalysisChange, AnalysisControls, AnalysisDiagnostics } from "./analysis-admin-api";
import { Panel, StatCard, ago } from "./acquisition-admin";
import { AnalysisAdminState, type AnalysisStateValue } from "./analysis-admin-state";

import { AdminHeader, focus, ghost, primary, secondary as button } from "./stations-admin/shared";
const badge: Record<string, string> = {
  pending: "bg-elevated text-muted", running: "bg-action/15 text-action", complete: "bg-action/15 text-action", failed: "bg-danger/15 text-danger", cancelled: "bg-warn/15 text-warn",
};

type Job = AnalysisDiagnostics["recent"][number];
function JobRow({ track, now, busy, run }: { track: Job; now: number; busy: boolean; run: (change: AnalysisChange) => void }) {
  return <li className="flex flex-wrap items-center gap-3 py-3">
    <div className="min-w-0 flex-1"><p className="truncate font-semibold">{track.title}</p>
      <p className="truncate text-sm text-muted">{track.artist} · {ago(track.updatedAt, now)}{track.attempts > 1 ? ` · ${track.attempts} attempts` : ""} · v{track.version}</p>
      {track.error && <p className="mt-1 break-words text-sm text-warn [overflow-wrap:anywhere]">{track.error}</p>}</div>
    <span className={`shrink-0 rounded-full px-2.5 py-1 text-xs font-semibold capitalize ${badge[track.status]}`}>{track.status}</span>
    {(track.status === "failed" || track.status === "cancelled") && <button type="button" className={button} disabled={busy}
      aria-label={`Retry analysis for ${track.title}`} onClick={() => run({ action: "retry", trackId: track.trackId })}>Retry</button>}
    {track.status === "pending" && <button type="button" className={button} disabled={busy}
      aria-label={`Cancel analysis for ${track.title}`} onClick={() => run({ action: "cancel", trackId: track.trackId })}>Cancel</button>}
  </li>;
}
const fields = [
  ["concurrency", "Concurrent files", 1, 4], ["intervalSec", "Seconds between new work", 5, 3600],
  ["maxDurationSec", "Longest track (seconds)", 10, 7200], ["timeoutSec", "Per-file time budget (seconds)", 10, 900],
  ["startHourUtc", "Schedule starts (UTC hour)", 0, 23], ["endHourUtc", "Schedule ends (UTC hour)", 0, 24],
] as const;
type Confirmation = { action: "reprocess-all" | "cancel-all"; title: string; description: string; label: string };

export function BrowserAnalysisAdmin({ user }: { user: BrowserUser }) {
  if (user.role !== "admin") return <section><h1 className="text-3xl font-bold">Analysis</h1>
    <p role="alert" className="mt-4 text-warn">An administrator account is required for this page.</p></section>;
  return <AnalysisAdmin key={user.id} />;
}

function AnalysisAdmin() {
  const [state, setState] = React.useState<AnalysisStateValue>({
    data: null, controls: null, dirty: false, controlsChanged: false, busy: true, saving: false, error: "", notice: "",
  });
  const [confirmation, setConfirmation] = React.useState<Confirmation | null>(null);
  const controller = React.useRef<AnalysisAdminState | null>(null);
  React.useEffect(() => {
    const current = new AnalysisAdminState(setState);
    controller.current = current;
    void current.load();
    const timer = window.setInterval(() => {
      if (document.visibilityState === "visible") void current.load(true);
    }, 6_000);
    return () => { window.clearInterval(timer); current.dispose(); controller.current = null; };
  }, []);

  const { data, controls } = state;
  const [now, setNow] = React.useState(() => Date.now());
  React.useEffect(() => { const t = window.setInterval(() => setNow(Date.now()), 1000); return () => window.clearInterval(t); }, []);
  const run = (change: AnalysisChange) => void controller.current?.change(change);
  const edit = (patch: Partial<AnalysisControls>) => {
    if (controls) controller.current?.edit({ ...controls, ...patch });
  };
  const queuing = data?.backfill?.status === "queuing";
  const running = data?.recent.filter((track) => track.status === "running") ?? [];
  const waiting = data?.recent.filter((track) => track.status === "pending") ?? [];
  const finished = data?.recent.filter((track) => track.status !== "running" && track.status !== "pending") ?? [];
  const coverage = data && data.total ? data.covered / data.total : 0;
  const mode = !data || !controls ? null : !controls.enabled ? ["Off", "bg-elevated text-muted"] : controls.paused ? ["Paused", "bg-warn/15 text-warn"] : ["Active", "bg-action/15 text-action"];
  return <section className="mx-auto max-w-5xl space-y-6 pb-16">
    <AdminHeader icon={Waves} title="Analysis" description="Mint listens to every song to measure tempo, key, loudness, structure and mood. Smart Fades, DJ and smart playlists build on it."
      actions={<>
        {mode && <span className={`inline-flex items-center gap-1.5 rounded-full px-3 py-1.5 text-xs font-bold ${mode[1]}`}>
          <span className={`size-1.5 rounded-full bg-current ${mode[0] === "Active" ? "animate-pulse motion-reduce:animate-none" : ""}`} aria-hidden />{mode[0]}</span>}
        <button type="button" aria-label="Refresh diagnostics" className={ghost} disabled={state.busy} onClick={() => void controller.current?.load()}>
          <RefreshCw className={`size-4 ${state.busy ? "animate-spin motion-reduce:animate-none" : ""}`} aria-hidden />Refresh</button>
      </>} />
    {state.error && <div role="alert" className="rounded-2xl border border-danger/40 bg-danger/10 p-4 text-sm text-danger"><p>{state.error}</p>
      <button type="button" className={`${button} mt-3`} disabled={state.busy} onClick={() => void controller.current?.load()}>Retry loading diagnostics</button></div>}
    {state.notice && <p role="status" className="rounded-2xl border border-line/50 bg-surface/60 px-4 py-3 text-sm text-muted">{state.notice}</p>}
    {!data && state.busy && <p role="status" className="text-muted">{state.saving ? "Updating analysis…" : "Loading analysis diagnostics…"}</p>}
    {data && controls && <>
      <div className="grid grid-cols-2 gap-3 lg:grid-cols-5">
        <StatCard icon={<AudioWaveform className="size-3.5" aria-hidden />} label="Analyzing" value={data.statuses.running ?? 0} tone={data.statuses.running ? "action" : undefined} hint={data.statuses.running ? "in progress now" : "idle"} />
        <StatCard icon={<ListOrdered className="size-3.5" aria-hidden />} label="Waiting" value={data.statuses.pending ?? 0} tone={(data.statuses.pending ?? 0) > 50 ? "warn" : undefined} hint={data.statuses.pending ? "queued for a worker" : "nothing waiting"} />
        <StatCard icon={<CheckCircle2 className="size-3.5" aria-hidden />} label="Analyzed" value={data.covered} hint={`${data.v2Covered} v2 · ${data.v1Covered} v1`} />
        <StatCard icon={<AlertTriangle className="size-3.5" aria-hidden />} label="Failed" value={data.statuses.failed ?? 0} tone={data.statuses.failed ? "danger" : undefined} hint={`${data.statuses.cancelled ?? 0} cancelled`} />
        <StatCard icon={<Gauge className="size-3.5" aria-hidden />} label="Coverage" value={`${Math.floor(coverage * 100)}%`} hint={`${data.total - data.covered} still to analyze`} />
      </div>
      <Panel title="Measured audio" icon={<AudioWaveform className="size-5 text-action" aria-hidden />}>
        <p className="text-sm text-muted" id="analysis-coverage">{data.covered} of {data.total} playable tracks analyzed · {data.v2Covered} v2 · {data.v1Covered} v1</p>
        <div className="mt-3 h-2.5 overflow-hidden rounded-full bg-elevated" role="progressbar" aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(coverage * 100)} aria-labelledby="analysis-coverage">
          <div className="h-full rounded-full bg-action transition-all duration-700" style={{ width: `${Math.max(coverage ? 1 : 0, coverage * 100)}%` }} />
        </div>
        <div className="mt-5 flex flex-wrap gap-2">
          <button type="button" className={primary} disabled={state.busy || queuing} onClick={() => run({ action: "process-all" })}>Analyze all missing files</button>
          <button type="button" className={button} disabled={state.busy || queuing} onClick={() => run({ action: "upgrade-v1" })}>Upgrade v1 tracks</button>
          <button type="button" className={button} disabled={state.busy} onClick={() => run({ action: "retry-failed" })}>Retry failed</button>
          <button type="button" className={button} disabled={state.busy || queuing} onClick={() => setConfirmation({
            action: "reprocess-all", title: "Reprocess entire library?", label: "Reprocess library",
            description: "Reprocess playable files, including completed, failed and cancelled files? Active and pending jobs are kept. Originals are unchanged.",
          })}>Reprocess entire library</button>
          <button type="button" className={`${button} !text-danger`} disabled={state.busy} onClick={() => setConfirmation({
            action: "cancel-all", title: "Cancel pending and running analysis?", label: "Cancel analysis",
            description: "Cancel pending and running analysis and stop queueing? Originals and completed measurements are kept.",
          })}>Cancel pending and running</button>
        </div>
        {data.backfill && <div className="mt-4 rounded-xl bg-elevated/60 p-3 text-sm text-muted" role="status">
          <p className="font-semibold text-fg">Library scan: {data.backfill.status} · {data.backfill.mode}</p>
          <p>{data.backfill.scanned} of {data.backfill.total} tracks checked; {data.backfill.queued} jobs queued.</p>
          {data.backfill.status === "queued" && <p>Queueing is complete; processing may still be running.</p>}
        </div>}
      </Panel>
      <Panel title="Now analyzing" icon={<Loader2 className={`size-5 text-action ${running.length ? "animate-spin motion-reduce:animate-none" : ""}`} aria-hidden />} count={running.length}>
        {running.length ? <ul className="space-y-3">{running.map((track) => <li key={track.trackId} className="flex items-center gap-3 rounded-2xl border border-action/30 bg-action/5 p-4">
          <div className="min-w-0 flex-1"><p className="truncate font-semibold">{track.title}</p>
            <p className="truncate text-sm text-muted">{track.artist}</p>
            <p className="mt-0.5 text-xs text-faint">Started {ago(track.updatedAt, now)}{track.attempts > 1 ? ` · attempt ${track.attempts}` : ""}</p></div>
          <span className="inline-flex shrink-0 items-center gap-1.5 rounded-full bg-action/15 px-2.5 py-1 text-xs font-semibold text-action"><span className="size-1.5 animate-pulse rounded-full bg-action" aria-hidden />Listening</span>
          <button type="button" className={button} disabled={state.busy} aria-label={`Cancel analysis for ${track.title}`} onClick={() => run({ action: "cancel", trackId: track.trackId })}>Cancel</button>
        </li>)}</ul> : <p className="text-sm text-muted">Nothing is being analyzed right now.</p>}
      </Panel>
      <Panel title="Up next" icon={<ListOrdered className="size-5 text-muted" aria-hidden />} count={data.statuses.pending ?? 0}>
        {waiting.length ? <ul className="divide-y divide-line/50">{waiting.map((track) => <JobRow key={track.trackId} track={track} now={now} busy={state.busy} run={run} />)}</ul>
          : <p className="text-sm text-muted">{data.statuses.pending ? "Waiting jobs are not in the recent window yet." : "The queue is empty."}</p>}
      </Panel>
      <Panel title="Recent analysis jobs" icon={<Clock className="size-5 text-muted" aria-hidden />} count={finished.length}>
        {finished.length ? <ul className="divide-y divide-line/50">{finished.map((track) => <JobRow key={track.trackId} track={track} now={now} busy={state.busy} run={run} />)}</ul>
          : <p className="text-sm text-muted">No analysis jobs reported.</p>}
      </Panel>
      <Panel title="Analysis workers" icon={<Server className="size-5 text-muted" aria-hidden />} count={data.workers.length}>
        {!data.workers.length ? <p className="text-sm text-muted">No analysis workers have reported in the last 24 hours.</p> :
          <ul className="grid grid-cols-1 gap-3 sm:grid-cols-2">{data.workers.map((worker) => <li key={worker.id} className="min-w-0 break-words rounded-2xl border border-line/50 bg-elevated/40 p-4 text-sm">
            <p className="flex items-center gap-2 font-semibold"><span className={`size-2 rounded-full ${worker.online ? "bg-action" : "bg-faint"}`} aria-hidden />
              <span className="min-w-0 truncate" title={worker.id}>{worker.id}</span><span className="ml-auto shrink-0 text-xs font-medium text-muted">{worker.online ? "Online" : "Offline"} · {worker.mode}</span></p>
            <p className="mt-2 text-muted">{worker.completedCount} completed · {worker.failedCount} failed{worker.avgDurationMs ? ` · avg ${(worker.avgDurationMs / 1000).toFixed(1)}s` : ""}</p>
            {(worker.engineVersion || worker.activeTrackId) && <p className="mt-1 text-xs text-faint">{[worker.engineVersion, worker.activeTrackId ? `active ${worker.activeTrackId.slice(0, 8)}` : ""].filter(Boolean).join(" · ")}</p>}
            {!!worker.capabilities?.length && <p className="mt-1 text-xs text-faint">Capabilities: {worker.capabilities.join(", ")}</p>}
            {(worker.error || worker.lastError) && <p className="mt-2 text-warn">{worker.error ?? worker.lastError}</p>}
          </li>)}</ul>}
      </Panel>
      <Panel title="Schedule and resource limits" icon={<SlidersHorizontal className="size-5 text-muted" aria-hidden />}>
        <p id="analysis-controls" className="max-w-prose text-sm text-muted">Pausing keeps the queue and completed measurements. Hours use UTC; equal hours run all day. Server configuration can force remote-only mode.</p>
        {state.controlsChanged && <div role="alert" className="mt-4 rounded-xl bg-warn/10 p-3 text-sm text-warn">
          The server controls changed while you were editing. Use the current controls before making changes.
          <button type="button" className={`${button} ml-3`} disabled={state.busy} onClick={() => controller.current?.useCurrentControls()}>Use current controls</button>
        </div>}
        <form className="mt-4 space-y-4" onSubmit={(event) => { event.preventDefault(); run({ action: "settings", controls }); }}>
          <fieldset disabled={state.busy} className="space-y-4"><legend className="sr-only">Audio analysis controls</legend>
            <div className="flex flex-wrap gap-3">
              <label className="flex min-h-11 items-center gap-2 rounded-full bg-elevated px-4 text-sm font-semibold"><input type="checkbox" className="accent-action" checked={controls.enabled} onChange={(event) => edit({ enabled: event.target.checked })} />Enable analysis</label>
              <label className="flex min-h-11 items-center gap-2 rounded-full bg-elevated px-4 text-sm font-semibold"><input type="checkbox" className="accent-action" checked={controls.paused} onChange={(event) => edit({ paused: event.target.checked })} />Pause analysis</label>
            </div>
            <label className="flex max-w-md flex-col gap-2 text-sm">Execution mode
              <select value={controls.executionMode} onChange={(event) => edit({ executionMode: event.target.value as AnalysisControls["executionMode"] })}
                className={`min-h-11 rounded-xl bg-elevated px-3 ring-1 ring-line/60 ${focus}`}>
                <option value="remote-only">Remote only</option><option value="prefer-remote">Prefer remote</option><option value="hybrid">Hybrid</option>
              </select>
            </label>
            <div className="grid gap-4 sm:grid-cols-2 lg:grid-cols-3">{fields.map(([key, label, min, max]) =>
              <label key={key} className="flex flex-col gap-2 text-sm">{label}
                <input type="number" min={min} max={max} step={1} required value={controls[key]}
                  onChange={(event) => edit({ [key]: Number(event.target.value) })} className={`min-h-11 rounded-xl bg-elevated px-3 ring-1 ring-line/60 ${focus}`} />
              </label>)}</div>
            <button type="submit" className={primary} disabled={state.busy || !state.dirty || state.controlsChanged}>Save resource controls</button>
          </fieldset>
        </form>
      </Panel>
      {!!data.notes.length && <aside className="max-w-prose px-1 text-sm text-muted"><h2 className="font-semibold text-fg">About analysis</h2>
        <ul className="mt-3 list-disc space-y-2 pl-5">{data.notes.map((note) => <li key={note}>{note}</li>)}</ul></aside>}
    </>}
    <ConfirmDialog open={confirmation !== null} onOpenChange={(open) => { if (!open) setConfirmation(null); }}
      title={confirmation?.title ?? "Confirm action"} description={confirmation?.description} confirmLabel={confirmation?.label}
      tone={confirmation?.action === "cancel-all" ? "danger" : "primary"} onConfirm={() => {
        if (!confirmation) return;
        const action = confirmation.action;
        setConfirmation(null);
        run({ action });
      }} />
  </section>;
}
