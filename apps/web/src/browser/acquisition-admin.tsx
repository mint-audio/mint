"use client";

import { forgetHosts } from "@/lib/host/store";
import { pictureUrl } from "@mint/client/picture";
import * as React from "react";
import { Activity, AlertTriangle, CheckCircle2, Clock, Disc3, Download, Hourglass, Library, ListOrdered, Sprout, RefreshCw, RotateCcw, ShieldAlert, Trash2, Loader2, ListChecks } from "lucide-react";
import { Dialog, Switch } from "@/components/ui/interactive";
import { useToast } from "@/components/ui/toast";
import type { BrowserUser } from "./auth-api";
import type { AcquisitionFilter } from "./acquisition-admin-api";
import { AcquisitionAdminState, type AcquisitionStateValue } from "./acquisition-admin-state";

import { AdminHeader, dangerFill, danger, focus, secondary as button } from "./stations-admin/shared";

export function BrowserAcquisitionAdmin({ user }: { user: BrowserUser }) {
  if (user.role !== "admin") return <section><h1 className="text-3xl font-bold">Activity</h1>
    <p role="alert" className="mt-4 text-warn">An administrator account is required for this page.</p></section>;
  return <AcquisitionAdmin key={user.id} />;
}

type Active = {
  trackId: string; state: "queued" | "running"; pos: number; attempts: number; createdAt: string; nextAttemptAt: string;
  leaseExpiresAt: string | null; title: string; artist: string; album: string; stage: string; progress: number;
  detail: string; artworkUrl: string | null; provider: string; requestedBy: string; background?: boolean;
};
type Recent = { trackId: string; state: string; attempts: number; updatedAt: string; tookSecs: number; title: string; artist: string; artworkUrl: string | null; error: string };
type Stats = { queued: number; queuedDue: number; running: number; completed24h: number; completed1h: number; completedTotal?: number; failed24h: number; failedTotal: number; backgroundQueued?: number; oldestQueuedSecs: number | null; avgSecs: number | null };
type Overview = { now: string; stats: Stats; active: Active[]; recent: Recent[] };

export const duration = (secs: number | null | undefined) => {
  if (secs == null || secs < 0) return "—";
  if (secs < 60) return `${secs}s`;
  if (secs < 3600) return `${Math.floor(secs / 60)}m ${secs % 60}s`;
  return `${Math.floor(secs / 3600)}h ${Math.floor((secs % 3600) / 60)}m`;
};
export const ago = (iso: string, now: number) => `${duration(Math.max(0, Math.round((now - Date.parse(iso)) / 1000)))} ago`;

function Cover({ url, size = "size-12" }: { url: string | null; size?: string }) {
  return <span className={`grid ${size} shrink-0 place-items-center overflow-hidden rounded-lg bg-elevated text-faint ring-1 ring-line/50`}>
    {url ? <img src={pictureUrl(url)} alt="" loading="lazy" className="size-full object-cover" /> : <Disc3 className="size-5" aria-hidden />}
  </span>;
}

export function StatCard({ icon, label, value, hint, tone }: { icon: React.ReactNode; label: string; value: React.ReactNode; hint?: string; tone?: "warn" | "danger" | "action" }) {
  const color = tone === "danger" ? "text-danger" : tone === "warn" ? "text-warn" : tone === "action" ? "text-action" : "text-muted";
  return <div className="rounded-2xl border border-line/50 bg-surface/60 p-4">
    <div className={`flex items-center gap-2 text-[11px] font-bold uppercase tracking-[.12em] ${color}`}>{icon}{label}</div>
    <p className="mt-2 text-3xl font-extrabold tabular-nums tracking-tight">{value}</p>
    {hint && <p className="mt-1 text-xs text-faint">{hint}</p>}
  </div>;
}

function useOverview() {
  const [overview, setOverview] = React.useState<Overview | null>(null);
  const [error, setError] = React.useState("");
  const [updated, setUpdated] = React.useState(0);
  const load = React.useCallback(async (signal?: AbortSignal) => {
    try {
      const response = await fetch("/api/admin/acquisition-overview", { credentials: "same-origin", mode: "cors", cache: "no-store", signal });
      if (!response.ok) throw new Error(`Activity request failed (${response.status}).`);
      setOverview(await response.json() as Overview); setError(""); setUpdated(Date.now());
    } catch (failure) {
      if (!signal?.aborted) setError(failure instanceof Error ? failure.message : "Activity is unavailable.");
    }
  }, []);
  React.useEffect(() => {
    const controller = new AbortController();
    void load(controller.signal);
    const timer = window.setInterval(() => { if (!document.hidden) void load(controller.signal); }, 4000);
    return () => { controller.abort(); window.clearInterval(timer); };
  }, [load]);
  return { overview, error, updated, reload: () => load() };
}

function RunningCard({ job, now }: { job: Active; now: number }) {
  const pct = Math.max(2, Math.min(100, Math.round((job.progress ?? 0) * (job.progress <= 1 ? 100 : 1))));
  return <li className="rounded-2xl border border-action/30 bg-action/5 p-4">
    <div className="flex items-center gap-3">
      <Cover url={job.artworkUrl} size="size-14" />
      <div className="min-w-0 flex-1">
        <p className="truncate font-semibold">{job.title}</p>
        <p className="truncate text-sm text-muted">{job.artist}{job.album ? ` · ${job.album}` : ""}</p>
        <p className="mt-0.5 text-xs text-faint">Started {ago(job.createdAt, now)} · requested by {job.requestedBy || "a member"}{job.attempts > 1 ? ` · attempt ${job.attempts}` : ""}</p>
      </div>
      <span className="inline-flex shrink-0 items-center gap-1.5 rounded-full bg-action/15 px-2.5 py-1 text-xs font-semibold capitalize text-action">
        <span className="size-1.5 animate-pulse rounded-full bg-action" aria-hidden />{job.stage || "running"}</span>
    </div>
    <div className="mt-3 h-1.5 overflow-hidden rounded-full bg-elevated" role="progressbar" aria-valuenow={pct} aria-valuemin={0} aria-valuemax={100} aria-label={`${job.title} progress`}>
      <div className="h-full rounded-full bg-action transition-all duration-700" style={{ width: `${pct}%` }} />
    </div>
    {job.detail && <p className="mt-2 break-words text-xs text-muted [overflow-wrap:anywhere]">{job.detail}</p>}
  </li>;
}

function QueueRow({ job, now }: { job: Active; now: number }) {
  const due = Date.parse(job.nextAttemptAt) <= now;
  return <li className="flex items-center gap-3 py-3">
    <span className="w-7 shrink-0 text-center text-sm font-bold tabular-nums text-faint">{job.pos}</span>
    <Cover url={job.artworkUrl} />
    <div className="min-w-0 flex-1">
      <p className="truncate font-semibold">{job.title}</p>
      <p className="truncate text-sm text-muted">{job.artist}{job.album ? ` · ${job.album}` : ""}</p>
    </div>
    <div className="hidden shrink-0 text-right text-xs text-faint sm:block">
      <p>Waiting {duration(Math.max(0, Math.round((now - Date.parse(job.createdAt)) / 1000)))}</p>
      <p>{job.requestedBy || "member"}</p>
    </div>
    {job.background && <span className="shrink-0 rounded-full bg-action/15 px-2 py-0.5 text-xs font-semibold text-action" title="Library growth; runs only when nothing else is waiting">growth</span>}
    {job.attempts > 0 && <span className="shrink-0 rounded-full bg-warn/15 px-2 py-0.5 text-xs font-semibold text-warn">retry {job.attempts}</span>}
    {!due && <span className="shrink-0 rounded-full bg-elevated px-2 py-0.5 text-xs text-muted" title="Backing off before the next attempt">in {duration(Math.round((Date.parse(job.nextAttemptAt) - now) / 1000))}</span>}
  </li>;
}

export function Panel({ title, icon, count, children }: { title: string; icon: React.ReactNode; count?: number; children: React.ReactNode }) {
  return <section className="rounded-2xl border border-line/50 bg-surface/60 p-5 sm:p-6">
    <h2 className="flex items-center gap-2 text-lg font-bold">{icon}{title}{count != null && <span className="rounded-full bg-elevated px-2 py-0.5 text-xs font-semibold text-muted">{count}</span>}</h2>
    <div className="mt-4">{children}</div>
  </section>;
}

function LiveOverview() {
  const { overview, error, updated, reload } = useOverview();
  const [now, setNow] = React.useState(() => Date.now());
  React.useEffect(() => { const t = window.setInterval(() => setNow(Date.now()), 1000); return () => window.clearInterval(t); }, []);
  if (!overview) return <p role="status" className="text-muted">{error || "Loading live activity…"}</p>;
  const { stats, active, recent } = overview;
  const running = active.filter((job) => job.state === "running");
  const queued = active.filter((job) => job.state === "queued");
  const eta = stats.queued && stats.avgSecs ? Math.round((stats.queued * stats.avgSecs) / Math.max(1, stats.running || 1)) : null;
  return <>
    {error && <p role="alert" className="text-sm text-warn">{error} Showing the last update.</p>}
    <div className="grid grid-cols-2 gap-3 lg:grid-cols-5">
      <StatCard icon={<Download className="size-3.5" aria-hidden />} label="Downloading" value={stats.running} tone={stats.running ? "action" : undefined} hint={stats.running ? "in progress now" : "idle"} />
      <StatCard icon={<ListOrdered className="size-3.5" aria-hidden />} label="In queue" value={stats.queued} tone={stats.queued > 10 ? "warn" : undefined}
        hint={stats.queued ? `oldest waiting ${duration(stats.oldestQueuedSecs)}` : "nothing waiting"} />
      <StatCard icon={<CheckCircle2 className="size-3.5" aria-hidden />} label="Completed · 24h" value={stats.completed24h}
        hint={`${stats.completed1h} in the last hour · avg ${duration(stats.avgSecs)}`} />
      <StatCard icon={<AlertTriangle className="size-3.5" aria-hidden />} label="Failed · 24h" value={stats.failed24h} tone={stats.failed24h ? "danger" : undefined}
        hint={`${stats.failedTotal} failed overall`} />
      <StatCard icon={<Library className="size-3.5" aria-hidden />} label="Total acquired" value={stats.completedTotal ?? 0} hint="songs added, all time" />
    </div>
    <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-faint">
      <span className="inline-flex items-center gap-1.5"><span className="size-1.5 animate-pulse rounded-full bg-action" aria-hidden />Live · updated {updated ? ago(new Date(updated).toISOString(), now) : "just now"}{eta ? ` · queue clears in about ${duration(eta)}` : ""}</span>
      <button type="button" onClick={() => void reload()} className={`inline-flex min-h-11 items-center gap-1.5 rounded-full px-3 font-semibold text-muted hover:bg-elevated hover:text-fg ${focus}`}><RefreshCw className="size-3.5" aria-hidden />Refresh now</button>
    </div>
    <Panel title="Now downloading" icon={<Download className="size-5 text-action" aria-hidden />} count={running.length}>
      {running.length ? <ul className="space-y-3">{running.map((job) => <RunningCard key={job.trackId} job={job} now={now} />)}</ul>
        : <p className="text-sm text-muted">Nothing is downloading right now.</p>}
    </Panel>
    <Panel title="Up next" icon={<Hourglass className="size-5 text-warn" aria-hidden />} count={stats.queued}>
      {queued.length ? <>
        <ul className="divide-y divide-line/60">{queued.map((job) => <QueueRow key={job.trackId} job={job} now={now} />)}</ul>
        {stats.queued > queued.length && <p className="mt-3 text-xs text-faint">Showing the first {queued.length} of {stats.queued}.</p>}
        <p className="mt-3 text-xs text-faint">Songs a member plays or queues jump to the front. Imports take turns, so a big one never holds up the rest.</p>
      </> : <p className="text-sm text-muted">The queue is empty.</p>}
    </Panel>
    <Panel title="Recently finished" icon={<Clock className="size-5 text-muted" aria-hidden />}>
      {recent.length ? <ul className="divide-y divide-line/60">{recent.map((job) => <li key={job.trackId} className="flex items-center gap-3 py-3">
        <Cover url={job.artworkUrl} size="size-10" />
        <div className="min-w-0 flex-1">
          <p className="truncate text-sm font-semibold">{job.title}</p>
          <p className="truncate text-xs text-muted">{job.artist}</p>
          {job.error && <p className="mt-0.5 break-words text-xs text-danger [overflow-wrap:anywhere]">{job.error}</p>}
        </div>
        <div className="shrink-0 text-right text-xs text-faint">
          <p className={job.state === "complete" ? "font-semibold text-action" : job.state === "failed" ? "font-semibold text-danger" : ""}>{job.state === "complete" ? `Done in ${duration(job.tookSecs)}` : job.state}</p>
          <p>{ago(job.updatedAt, now)}</p>
        </div>
      </li>)}</ul> : <p className="text-sm text-muted">No finished jobs yet.</p>}
    </Panel>
  </>;
}

type Growth = { enabled: boolean; queued: number; running: number; last: { at?: string; queued?: number; skipped?: string; notes?: string[] } | null;
  artists: { id: string; name: string; tier: "full" | "probe"; discoveredFrom: string | null; albums: number; complete: boolean; lastChecked: string | null }[] };

function GrowthCard() {
  const { showToast } = useToast();
  const [growth, setGrowth] = React.useState<Growth | null>(null);
  const [busy, setBusy] = React.useState(false);
  const call = React.useCallback(async (body?: object) => {
    const response = await fetch("/api/admin/library-growth", {
      method: body ? "POST" : "GET", credentials: "same-origin", mode: "cors", cache: "no-store",
      ...(body ? { headers: { "content-type": "application/json" }, body: JSON.stringify(body) } : {}),
    });
    const out = await response.json().catch(() => null) as (Growth & { error?: string }) | null;
    if (!response.ok || !out) throw new Error(out?.error ?? `Library growth request failed (${response.status}).`);
    setGrowth(out);
  }, []);
  React.useEffect(() => {
    void call().catch(() => undefined);
    const timer = window.setInterval(() => { if (!document.hidden) void call().catch(() => undefined); }, 15000);
    return () => window.clearInterval(timer);
  }, [call]);
  const act = async (body: object, done?: string) => {
    setBusy(true);
    try { await call(body); if (done) showToast(done, "success"); } catch (failure) { showToast(failure instanceof Error ? failure.message : "Request failed", "error"); } finally { setBusy(false); }
  };
  if (!growth) return null;
  const full = growth.artists.filter((a) => a.tier === "full");
  const probes = growth.artists.filter((a) => a.tier === "probe");
  return <Panel title="Background library growth" icon={<Sprout className="size-5 text-action" aria-hidden />}>
    <div className="flex flex-wrap items-start justify-between gap-4">
      <p className="max-w-xl text-sm text-muted">Slowly completes albums members listen to, collects full catalogues of favourite artists (re-checked weekly for new releases) and samples a few similar artists.
        These downloads only run when no member or DJ song is waiting.</p>
      <Switch label="Background library growth" checked={growth.enabled} disabled={busy} onCheckedChange={(enabled) => void act({ action: "toggle", enabled })} />
    </div>
    <p className="mt-4 text-sm text-muted">{growth.queued + growth.running} background {growth.queued + growth.running === 1 ? "song" : "songs"} in progress
      {growth.last?.at ? ` · last check ${new Date(growth.last.at).toLocaleTimeString()}${growth.last.skipped ? ` (${growth.last.skipped.toLowerCase()})` : growth.last.queued ? ` queued ${growth.last.queued} songs` : " found nothing new"}` : ""}</p>
    {growth.last?.notes?.length ? <p className="mt-1 text-xs text-faint">{growth.last.notes.join(" · ")}</p> : null}
    {growth.artists.length > 0 && <div className="mt-4 grid gap-4 sm:grid-cols-2">
      <div><h3 className="text-xs font-bold uppercase tracking-wide text-faint">Building full catalogues</h3>
        <ul className="mt-2 space-y-1 text-sm">{full.length ? full.map((a) => <li key={a.id} className="flex justify-between gap-2"><span className="truncate">{a.name}</span><span className="shrink-0 text-xs text-muted">{a.complete ? "complete" : "in progress"}</span></li>) : <li className="text-muted">None yet</li>}</ul></div>
      <div><h3 className="text-xs font-bold uppercase tracking-wide text-faint">Similar artists being sampled</h3>
        <ul className="mt-2 space-y-1 text-sm">{probes.length ? probes.map((a) => <li key={a.id} className="flex justify-between gap-2"><span className="truncate">{a.name}</span><span className="shrink-0 truncate text-xs text-muted">{a.discoveredFrom ? `like ${a.discoveredFrom}` : ""}</span></li>) : <li className="text-muted">None yet</li>}</ul></div>
    </div>}
    {growth.enabled && <button type="button" className={`${button} mt-4`} disabled={busy} onClick={() => void act({ action: "run" }, "Growth check started")}>
      {busy ? <Loader2 className="size-4 animate-spin" aria-hidden /> : <RefreshCw className="size-4" aria-hidden />}Check now</button>}
  </Panel>;
}

const statePill: Record<string, string> = {
  queued: "bg-warn/15 text-warn", running: "bg-action/15 text-action", complete: "bg-action/15 text-action",
  failed: "bg-danger/15 text-danger", cancelled: "bg-elevated text-muted",
};

function DangerZone() {
  const { showToast } = useToast();
  const [open, setOpen] = React.useState(false);
  const [text, setText] = React.useState("");
  const [busy, setBusy] = React.useState(false);
  const reset = async () => {
    setBusy(true);
    try {
      const response = await fetch("/api/admin/djx", {
        method: "POST", credentials: "same-origin", mode: "cors", cache: "no-store",
        headers: { "content-type": "application/json" }, body: JSON.stringify({ action: "reset-library", confirm: "RESET" }),
      });
      const out = await response.json().catch(() => null) as { tracks?: number; files?: number; error?: string } | null;
      if (!response.ok) throw new Error(out?.error ?? `Reset failed (${response.status})`);
      forgetHosts();
      showToast(`Mint reset: ${out?.tracks ?? 0} songs and ${out?.files ?? 0} audio files removed`, "success");
      setOpen(false);
      setTimeout(() => window.location.reload(), 1200);
    } catch (failure) { showToast(failure instanceof Error ? failure.message : "Reset failed", "error"); } finally { setBusy(false); }
  };
  return <>
    <section className="mt-10 rounded-2xl border border-danger/40 bg-danger/5 p-5 sm:p-6" aria-labelledby="danger-zone">
      <div className="flex flex-wrap items-center justify-between gap-4">
        <div className="min-w-0 max-w-xl">
          <h2 id="danger-zone" className="flex items-center gap-2 text-lg font-bold text-danger"><ShieldAlert className="size-5" aria-hidden />Danger zone</h2>
          <p className="mt-2 text-sm text-muted"><span className="font-semibold text-fg">Deleted:</span> every acquired song and its audio files, plus likes, playlists, folders, listening history, queues and imports, for all members.</p>
          <p className="mt-2 text-sm text-muted"><span className="font-semibold text-fg">Kept:</span> accounts, invitations, settings and DJ personas, so Mint feels freshly deployed.</p>
        </div>
        <button type="button" className={danger} onClick={() => { setText(""); setOpen(true); }}>
          <Trash2 className="size-4" aria-hidden />Reset Mint</button>
      </div>
    </section>
    <Dialog open={open} onOpenChange={setOpen} title="Reset Mint?">
      <p className="text-sm text-muted">This permanently deletes all acquired songs and every member&rsquo;s likes, playlists and history. It can&rsquo;t be undone. Type <strong className="text-fg">RESET</strong> to continue.</p>
      <input className={`mt-4 block w-full rounded-xl bg-bg/60 px-4 py-3 text-[15px] text-fg ring-1 ring-line/60 ${focus}`} value={text} onChange={(e) => setText(e.target.value)} autoComplete="off" aria-label="Type RESET to confirm" />
      <div className="mt-6 flex justify-end gap-2">
        <button type="button" className={button} onClick={() => setOpen(false)}>Cancel</button>
        <button type="button" className={dangerFill} disabled={text !== "RESET" || busy} onClick={() => void reset()}>
          {busy ? <Loader2 className="size-4 animate-spin" aria-hidden /> : <Trash2 className="size-4" aria-hidden />}Delete everything</button>
      </div>
    </Dialog>
  </>;
}

function AcquisitionAdmin() {
  const [state, setState] = React.useState<AcquisitionStateValue>({
    filter: "all", cursors: [null], data: null, busy: true, saving: false, error: "", notice: "",
  });
  const controller = React.useRef<AcquisitionAdminState | null>(null);
  React.useEffect(() => {
    const current = new AcquisitionAdminState(setState);
    controller.current = current;
    void current.load();
    return () => { current.dispose(); controller.current = null; };
  }, []);
  return <section className="mx-auto max-w-5xl space-y-6 pb-16">
    <AdminHeader icon={ListChecks} title="Activity" description="Watch downloads as they happen, see what’s waiting in line, and retry anything that failed." />
    <LiveOverview />
    <GrowthCard />
    <Panel title="Job history" icon={<ListOrdered className="size-5 text-muted" aria-hidden />}>
      <div className="flex flex-wrap items-end gap-3">
        <label className="flex flex-col gap-2 text-[11px] font-bold uppercase tracking-[.12em] text-muted">Job status
          <select value={state.filter} disabled={state.saving} onChange={(event) => void controller.current?.load(event.target.value as AcquisitionFilter, [null])}
            className={`min-h-11 rounded-xl bg-bg/60 px-3 text-sm font-normal normal-case tracking-normal text-fg ring-1 ring-line/60 ${focus}`}>
            <option value="all">All statuses</option><option value="queued">Queued</option><option value="running">Running</option>
            <option value="failed">Failed</option><option value="complete">Complete</option><option value="cancelled">Cancelled</option>
          </select>
        </label>
        <button type="button" className={button} disabled={state.busy} onClick={() => void controller.current?.load()}>Refresh jobs</button>
        {state.data?.jobs.some((item) => item.state === "failed" && item.retryAllowed) && <button type="button" className={button} disabled={state.busy}
          onClick={() => void controller.current?.retryFailed()}><RotateCcw className="size-4" aria-hidden />Retry all failed</button>}
      </div>
      {state.error && <div role="alert" className="mt-4 text-sm text-danger"><p>{state.error}</p>
        <button type="button" className={`${button} mt-3`} disabled={state.busy} onClick={() => void controller.current?.load()}>Retry loading jobs</button></div>}
      {state.notice && <p role="status" className="mt-4 text-sm text-muted">{state.notice}</p>}
      {state.busy && <p role="status" className="mt-4 text-muted">{state.saving ? "Retrying…" : "Loading acquisition jobs…"}</p>}
      {state.data && <>
        {!state.data.jobs.length ? <p className="mt-4 text-muted">No acquisition jobs in this view.</p> :
          <ul className="mt-4 divide-y divide-line/60">{state.data.jobs.map((item) => <li key={item.trackId} className="flex flex-wrap items-center justify-between gap-3 py-3">
            <div className="min-w-0"><p className="break-words font-semibold">{item.title}</p>
              <p className="break-words text-sm text-muted">{item.artist} · {item.attempts} attempts · updated {new Date(item.updatedAt).toLocaleString()}</p>
              {item.reason && <p className="break-words text-sm text-warn">{item.reason}</p>}
              {item.retryAt && <p className="text-sm text-muted">Tries again {new Date(item.retryAt).toLocaleString()}</p>}
              {item.state === "failed" && !item.retryAllowed && <p className="text-sm text-muted">Retry unavailable for this request.</p>}
            </div>
            <div className="flex items-center gap-2">
              <span className={`rounded-full px-2.5 py-1 text-xs font-semibold capitalize ${statePill[item.state] ?? "bg-elevated text-muted"}`}>{item.state}</span>
              {item.retryAllowed && item.state === "failed" && <button type="button" className={button} disabled={state.busy}
                aria-label={`Retry acquisition for ${item.title}`} onClick={() => void controller.current?.retry(item)}><RotateCcw className="size-4" aria-hidden />Retry</button>}
            </div>
          </li>)}</ul>}
        <div className="mt-4 flex flex-wrap gap-2">
          <button type="button" className={button} disabled={state.busy || state.cursors.length === 1}
            onClick={() => void controller.current?.load(state.filter, state.cursors.slice(0, -1))}>Previous</button>
          <button type="button" className={button} disabled={state.busy || !state.data.nextCursor}
            onClick={() => { if (state.data?.nextCursor) void controller.current?.load(state.filter, [...state.cursors, state.data.nextCursor]); }}>Next</button>
        </div>
        <p className="mt-3 text-xs text-faint">Jobs can change while you page through this list. Refresh to see the latest results.</p>
      </>}
    </Panel>
    <DangerZone />
  </section>;
}
