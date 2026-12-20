"use client";

import * as React from "react";
import { AlertTriangle, ArrowDownToLine, Check, CheckCircle2, Copy, Cpu, Download, HardDrive, Info, KeyRound, Loader2, Pencil, Plus, Power, RefreshCw, Server, Trash2, Users, Waves, Blocks } from "lucide-react";
import { Dialog, Switch, Tabs } from "@/components/ui/interactive";
import { useToast } from "@/components/ui/toast";
import type { BrowserUser } from "./auth-api";
import { Panel, StatCard } from "./acquisition-admin";
import { shareLabel, sourceStats, startLabel, successOf, type SourceStats, type SourceStatsPage } from "@mint/client/choosing";
import { mintRequest } from "./assistant";
import Link from "./link";
import { createWorker, deleteWorker, fetchWorkers, patchWorker, PLUGINS_SINCE, saveWorkerSettings, type Invite, type Kinds, type WorkerPatch, type WorkersOverview, type WorkerView } from "./workers-admin-api";
import { capabilityState, defaultWorkerName, detectPlatform, formatBytes, isNewerVersion, osLabel, phaseLabel, progressPercent, relativeTime, workerStatus, type Platform } from "./workers-admin-state";
import { AdminHeader, dangerFill, focus, primary, secondary as button } from "./stations-admin/shared";

const input = `block w-full rounded-xl bg-bg/60 px-4 py-3 text-[15px] text-fg ring-1 ring-line/60 ${focus}`;
const errorText = (failure: unknown) => failure instanceof Error ? failure.message : "Something went wrong. Try again.";

export function BrowserWorkersAdmin({ user }: { user: BrowserUser }) {
  if (user.role !== "admin") return <section><h1 className="text-3xl font-bold">Workers</h1>
    <p role="alert" className="mt-4 text-warn">An administrator account is required for this page.</p></section>;
  return <WorkersAdmin key={user.id} />;
}

function usePool(intervalMs: number) {
  const [data, setData] = React.useState<WorkersOverview | null>(null);
  const [error, setError] = React.useState("");
  const [loading, setLoading] = React.useState(true);
  const alive = React.useRef(true);
  const load = React.useCallback(async () => {
    try { const next = await fetchWorkers(); if (alive.current) { setData(next); setError(""); } }
    catch (failure) { if (alive.current) setError(errorText(failure)); }
    finally { if (alive.current) setLoading(false); }
  }, []);
  React.useEffect(() => {
    alive.current = true;
    const first = window.setTimeout(() => void load(), 0);
    const timer = window.setInterval(() => { if (!document.hidden) void load(); }, intervalMs);
    const visible = () => { if (!document.hidden) void load(); };
    document.addEventListener("visibilitychange", visible);
    return () => { alive.current = false; window.clearTimeout(first); window.clearInterval(timer); document.removeEventListener("visibilitychange", visible); };
  }, [load, intervalMs]);
  return { data, error, loading, reload: load };
}

function useNow() {
  const [now, setNow] = React.useState(() => Date.now());
  React.useEffect(() => { const t = window.setInterval(() => setNow(Date.now()), 1000); return () => window.clearInterval(t); }, []);
  return now;
}

async function copyText(text: string) {
  try { await navigator.clipboard.writeText(text); return true; } catch { return false; }
}

function CopyButton({ text, label, className = button }: { text: string; label: string; className?: string }) {
  const [done, setDone] = React.useState(false);
  return <button type="button" className={className} aria-label={`Copy ${label}`} onClick={async () => {
    if (await copyText(text)) { setDone(true); window.setTimeout(() => setDone(false), 1800); }
  }}>{done ? <Check className="size-4 text-action" aria-hidden /> : <Copy className="size-4" aria-hidden />}<span aria-live="polite">{done ? "Copied" : "Copy"}</span></button>;
}

function CodeBlock({ text, label }: { text: string; label: string }) {
  return <div className="rounded-xl bg-bg/70 ring-1 ring-line/60">
    <pre tabIndex={0} className={`overflow-x-auto whitespace-pre-wrap break-all p-3 font-mono text-xs leading-relaxed text-fg ${focus}`}>{text}</pre>
    <div className="flex justify-end border-t border-line/40 p-1.5"><CopyButton text={text} label={label} className={`${button} !px-3`} /></div>
  </div>;
}

function Skeleton({ className = "" }: { className?: string }) {
  return <div className={`animate-pulse rounded-xl bg-elevated/70 ${className}`} aria-hidden />;
}

function LoadingState() {
  return <div role="status" aria-label="Loading workers" className="space-y-4">
    <div className="grid grid-cols-2 gap-3 lg:grid-cols-5">{[0, 1, 2, 3, 4].map((i) => <Skeleton key={i} className="h-28" />)}</div>
    <div className="grid gap-4 md:grid-cols-2">{[0, 1].map((i) => <Skeleton key={i} className="h-72" />)}</div>
  </div>;
}

function Meter({ label, parts }: { label: string; parts: { name: string; value: number; tone: string }[] }) {
  const total = parts.reduce((sum, p) => sum + p.value, 0);
  return <div>
    <div className="flex items-baseline justify-between gap-2 text-xs"><span className="font-semibold text-muted">{label}</span>
      <span className="tabular-nums text-faint">{parts.map((p) => `${p.value} ${p.name}`).join(" · ")}</span></div>
    <div className="mt-1.5 flex h-1.5 overflow-hidden rounded-full bg-elevated" role="img" aria-label={`${label}: ${parts.map((p) => `${p.value} ${p.name}`).join(", ")}`}>
      {total > 0 && parts.map((p) => <div key={p.name} className={`${p.tone} transition-all duration-700`} style={{ width: `${(p.value / total) * 100}%` }} />)}
    </div>
  </div>;
}

function PoolSummary({ data }: { data: WorkersOverview }) {
  const { summary: s, pool } = data;
  return <>
    <div className="grid grid-cols-2 gap-3 lg:grid-cols-5">
      <StatCard icon={<Users className="size-3.5" aria-hidden />} label="Online" value={`${s.online}/${s.total}`} tone={s.online ? "action" : undefined} hint={s.online ? "helping right now" : "no one connected"} />
      <StatCard icon={<Waves className="size-3.5" aria-hidden />} label="Active jobs" value={s.activeJobs} tone={s.activeJobs ? "action" : undefined} hint="in progress on volunteers" />
      <StatCard icon={<Download className="size-3.5" aria-hidden />} label="Songs acquired" value={s.acquisitionDone} hint="by volunteers, all time" />
      <StatCard icon={<Cpu className="size-3.5" aria-hidden />} label="Tracks analysed" value={s.analysisDone} hint="by volunteers, all time" />
      <StatCard icon={<ArrowDownToLine className="size-3.5" aria-hidden />} label="Data shipped" value={formatBytes(s.bytes)} hint="uploaded to this server" />
    </div>
    <div className="grid gap-4 rounded-2xl border border-line/50 bg-surface/60 p-4 sm:grid-cols-2">
      <Meter label="Download queue" parts={[{ name: "open", value: pool.acquisition.open, tone: "bg-warn" }, { name: "claimed", value: pool.acquisition.claimed, tone: "bg-action" }]} />
      <Meter label="Analysis queue" parts={[{ name: "pending", value: pool.analysis.pending, tone: "bg-warn" }, { name: "running", value: pool.analysis.running, tone: "bg-action" }]} />
    </div>
  </>;
}

function PoolSettings({ data, onChanged }: { data: WorkersOverview; onChanged: () => Promise<void> }) {
  const { showToast } = useToast();
  const [busy, setBusy] = React.useState("");
  const [optimistic, setOptimistic] = React.useState<Partial<Kinds>>({});
  const set = async (kind: keyof Kinds, value: boolean) => {
    setBusy(kind); setOptimistic((o) => ({ ...o, [kind]: value }));
    try { await saveWorkerSettings({ [kind]: value }); await onChanged(); }
    catch (failure) { showToast(errorText(failure), "error"); }
    finally { setOptimistic((o) => { const { [kind]: _, ...rest } = o; return rest; }); setBusy(""); }
  };
  const rows: { kind: keyof Kinds; title: string; hint: string }[] = [
    { kind: "acquisition", title: "Let volunteers help with downloads", hint: "Volunteers fetch the audio; this server checks every file before adding it." },
    { kind: "analysis", title: "Let volunteers help with analysis", hint: "Volunteers measure tracks (tempo, loudness, key) and send results back." },
  ];
  return <Panel title="Pool settings" icon={<Server className="size-5 text-muted" aria-hidden />}>
    <ul className="divide-y divide-line/60">{rows.map((row) => <li key={row.kind} className="flex items-center justify-between gap-4 py-3 first:pt-0 last:pb-0">
      <div className="min-w-0"><p className="font-semibold">{row.title}</p><p className="text-sm text-muted">{row.hint}</p></div>
      <Switch label={row.title} checked={optimistic[row.kind] ?? data.settings[row.kind]} disabled={busy === row.kind} onCheckedChange={(v) => void set(row.kind, v)} />
    </li>)}</ul>
  </Panel>;
}

const dot: Record<string, string> = { online: "bg-action", offline: "bg-faint", disabled: "bg-danger", waiting: "bg-warn" };
const statusText: Record<string, string> = { online: "Online", offline: "Offline", disabled: "Disabled", waiting: "Waiting for first connection" };

function Chip({ children, tone = "bg-elevated text-muted", title }: { children: React.ReactNode; tone?: string; title?: string }) {
  return <span title={title} className={`inline-flex items-center gap-1 rounded-full px-2.5 py-1 text-xs font-semibold ${tone}`}>{children}</span>;
}

function CapabilityChip({ worker, kind }: { worker: WorkerView; kind: "acquisition" | "analysis" }) {
  const label = kind === "acquisition" ? "Downloads" : "Audio analysis";
  const state = capabilityState(worker, kind);
  if (state === "active") return <Chip tone="bg-action/15 text-action"><Check className="size-3" aria-hidden />{label}</Chip>;
  if (state === "paused") return <Chip title="Turned off for this worker">{label} · off</Chip>;
  if (state === "unsupported") return <Chip tone="bg-elevated text-faint" title="This worker reported it can’t do this on its system">{label} · unsupported</Chip>;
  return <Chip tone="bg-elevated text-faint">{label} · {worker.kinds[kind] ? "allowed" : "off"}</Chip>;
}

function CurrentJob({ job }: { job: WorkerView["current"][number] }) {
  const pct = progressPercent(job.progress);
  const label = phaseLabel(job.phase, job.kind);
  return <li className="rounded-xl border border-action/30 bg-action/5 p-3">
    <div className="flex items-center justify-between gap-2">
      <div className="min-w-0"><p className="truncate text-sm font-semibold">{job.title}</p>{job.artist && <p className="truncate text-xs text-muted">{job.artist}</p>}</div>
      <span className="inline-flex shrink-0 items-center gap-1.5 text-xs font-semibold text-action"><span className="size-1.5 animate-pulse rounded-full bg-action" aria-hidden />{label}{pct != null && ` ${pct}%`}</span>
    </div>
    <div className="mt-2 h-1.5 overflow-hidden rounded-full bg-elevated" role="progressbar" aria-label={`${label} ${job.title}`} aria-valuemin={0} aria-valuemax={100} aria-valuenow={pct ?? undefined}>
      <div className={`h-full rounded-full bg-action transition-all duration-700 ${pct == null ? "w-1/3 animate-pulse" : ""}`} style={pct == null ? undefined : { width: `${Math.max(3, pct)}%` }} />
    </div>
  </li>;
}

/** What one plugin on a volunteer's computer did for this server in the last 30 days. */
export function helped(page: SourceStatsPage | null, worker: string, plugin: string): string {
  const total: SourceStats | undefined = page?.sources.find(({ id }) => id === `program:${plugin}` || id === plugin)?.computers.find((computer) => computer.worker?.id === worker)?.total;
  if (!total?.tried) return "";
  return [`${total.saved.toLocaleString()} ${total.saved === 1 ? "song" : "songs"}`, total.startMs !== null && `answers in ${startLabel(total.startMs)}`, `${shareLabel(successOf(total)!)} worked`].filter(Boolean).join(" · ");
}

export function WorkerPlugins({ worker, page }: { worker: WorkerView; page: SourceStatsPage | null }) {
  // Before its first connection nobody knows what the program can do.
  if (!worker.lastSeenAt) return null;
  if (worker.protocol < PLUGINS_SINCE) return <p className="text-sm text-muted">This program is from before plugins. It keeps working as it did. Once it’s updated, it needs a plugin to download.</p>;
  return <section aria-label={`Plugins on ${worker.name}`}>
    <h4 className="flex items-center gap-2 text-sm font-semibold"><Blocks className="size-4 text-muted" aria-hidden />Plugins</h4>
    {worker.plugins.length ? <ul className="mt-1 divide-y divide-line/40">{worker.plugins.map(({ id, name, version, ready, trouble }) => {
      const did = helped(page, worker.id, id);
      return <li key={id} className="flex items-start justify-between gap-3 py-2 text-sm"><div className="min-w-0"><p className="truncate"><span className="font-semibold">{name}</span>{version && <span className="text-muted"> {version}</span>}</p>
        {did && <p className="text-xs tabular-nums text-muted">{did}</p>}{!ready && trouble && <p className="text-xs text-warn">{trouble}</p>}</div>
        <span className={`inline-flex shrink-0 items-center gap-1 text-xs font-semibold ${ready ? "text-action" : "text-warn"}`}>{ready ? <Check className="size-3.5" aria-hidden /> : <AlertTriangle className="size-3.5" aria-hidden />}{ready ? "Ready" : "Not ready"}</span></li>;
    })}</ul> : <p className="mt-1 text-sm text-muted">None may help yet, so it can’t download. Its owner adds one there with <code className="rounded bg-bg/60 px-1.5 py-0.5 font-mono text-xs">mint-worker plugins add</code></p>}
  </section>;
}

function WorkerCard({ worker, page, latest, now, busy, onPatch, onRename, onRotate, onRemove }: {
  worker: WorkerView; page: SourceStatsPage | null; latest: string | null; now: number; busy: boolean; onPatch: (patch: WorkerPatch) => void;
  onRename: () => void; onRotate: () => void; onRemove: () => void;
}) {
  const status = workerStatus(worker);
  const update = isNewerVersion(latest, worker.version);
  const disabled = worker.status === "disabled";
  const kindRows: { kind: keyof Kinds; label: string }[] = [{ kind: "acquisition", label: "Downloads" }, { kind: "analysis", label: "Analysis" }];
  return <li className={`flex flex-col gap-4 rounded-2xl border bg-surface/60 p-5 ${status === "online" ? "border-action/30" : "border-line/50"} ${disabled ? "opacity-80" : ""}`}>
    <div className="flex items-start gap-3">
      <span className="mt-1.5 grid size-3 shrink-0 place-items-center" role="img" aria-label={statusText[status]}>
        <span className={`size-2.5 rounded-full ${dot[status]} ${status === "online" ? "animate-pulse shadow-[0_0_0_4px_color-mix(in_oklab,var(--color-action)_25%,transparent)]" : ""}`} />
      </span>
      <div className="min-w-0 flex-1">
        <h3 className="truncate text-lg font-bold">{worker.name}</h3>
        <p className="truncate text-xs text-muted">{statusText[status]}{status !== "waiting" && ` · seen ${relativeTime(worker.lastSeenAt, now)}`}</p>
      </div>
      <div className="flex shrink-0 gap-1">
        <button type="button" className={`${button} !min-h-11 !min-w-11 !px-0`} aria-label={`Rename ${worker.name}`} onClick={onRename}><Pencil className="size-4" aria-hidden /></button>
      </div>
    </div>
    <div className="flex flex-wrap gap-2">
      <Chip><HardDrive className="size-3" aria-hidden />{osLabel(worker)}</Chip>
      {worker.version && <Chip>v{worker.version.replace(/^v/i, "")}</Chip>}
      {update && <Chip tone="bg-warn/15 text-warn" title={`Version ${latest} is available`}><ArrowDownToLine className="size-3" aria-hidden />Update available</Chip>}
      {worker.hostname && <Chip>{worker.hostname}</Chip>}
    </div>
    <div className="flex flex-wrap gap-2"><CapabilityChip worker={worker} kind="acquisition" /><CapabilityChip worker={worker} kind="analysis" /></div>
    <WorkerPlugins worker={worker} page={page} />
    {worker.current.length > 0
      ? <ul className="space-y-2" aria-label="Current work">{worker.current.map((job) => <CurrentJob key={job.jobId} job={job} />)}</ul>
      : <p className="rounded-xl bg-bg/40 px-3 py-2.5 text-sm text-muted">{status === "online" ? "Idle — waiting for work." : status === "waiting" ? "Hasn’t connected yet. Run its install code on the volunteer’s computer. Lost it? Press New code for another." : "Not doing anything right now."}</p>}
    <dl className="grid grid-cols-3 gap-2 text-center">
      {[["Songs", worker.stats.acquisitionDone], ["Analysed", worker.stats.analysisDone], ["Shipped", formatBytes(worker.stats.bytes)]].map(([k, v]) =>
        <div key={k} className="rounded-xl bg-bg/40 py-2"><dd className="text-base font-extrabold tabular-nums">{v}</dd><dt className="text-[11px] uppercase tracking-wide text-faint">{k}</dt></div>)}
    </dl>
    {worker.lastError && <p role="note" className="flex items-start gap-2 rounded-xl bg-danger/10 px-3 py-2 text-xs text-danger"><AlertTriangle className="mt-0.5 size-3.5 shrink-0" aria-hidden /><span className="min-w-0 break-words">{worker.lastError}</span></p>}
    <div className="mt-auto space-y-1 border-t border-line/40 pt-3">
      {kindRows.map(({ kind, label }) => <div key={kind} className="flex items-center justify-between gap-3">
        <span className="text-sm text-muted">Allow {label.toLowerCase()}</span>
        <Switch label={`Allow ${label.toLowerCase()} on ${worker.name}`} checked={worker.kinds[kind]} disabled={busy} onCheckedChange={(v) => onPatch({ kinds: { ...worker.kinds, [kind]: v } })} />
      </div>)}
      <div className="flex flex-wrap gap-2 pt-2">
        <button type="button" className={button} disabled={busy} onClick={() => onPatch({ status: disabled ? "active" : "disabled" })}><Power className="size-4" aria-hidden />{disabled ? "Enable" : "Disable"}</button>
        <button type="button" className={button} disabled={busy} onClick={onRotate}><KeyRound className="size-4" aria-hidden />New code</button>
        <button type="button" className={`${button} !text-danger`} disabled={busy} aria-label={`Remove ${worker.name}`} onClick={onRemove}><Trash2 className="size-4" aria-hidden />Remove</button>
      </div>
    </div>
  </li>;
}

const targetNames: Record<string, string> = {
  "windows-x86_64.exe": "Windows (64-bit)", "macos-aarch64": "Mac · Apple silicon", "macos-x86_64": "Mac · Intel",
  "linux-x86_64": "Linux (x86-64)", "linux-aarch64": "Linux (ARM64)",
};

function InvitePanel({ invite, workerName }: { invite: Invite; workerName: string }) {
  const [platform, setPlatform] = React.useState<Platform | "app" | "docker">(() => detectPlatform(navigator.userAgent));
  const tab = platform === "windows" || platform === "mac" || platform === "linux" ? "oneliner" : platform;
  const [oneliner, setOneliner] = React.useState<"unix" | "windows">(platform === "windows" ? "windows" : "unix");
  const downloads = Object.entries(invite.downloads);
  const tabs = [
    { value: "oneliner", label: "One-liner", content: <div className="space-y-3">
      <p className="text-sm text-muted">Paste this into a terminal on the volunteer’s computer. It installs the worker and connects it automatically.</p>
      <div role="group" aria-label="Operating system" className="flex gap-2">
        {([["unix", "Mac / Linux"], ["windows", "Windows (PowerShell)"]] as const).map(([value, label]) =>
          <button key={value} type="button" aria-pressed={oneliner === value} onClick={() => setOneliner(value)}
            className={`min-h-11 rounded-full px-3 text-xs font-semibold ${focus} ${oneliner === value ? "bg-action/15 text-action ring-1 ring-action/40" : "bg-elevated text-muted hover:bg-hover"}`}>{label}</button>)}
      </div>
      <CodeBlock text={invite.commands[oneliner]} label="install command" />
    </div> },
    { value: "app", label: "Download app", content: <div className="space-y-3">
      <p className="text-sm text-muted">Download the worker, open it, and paste the code below when asked.</p>
      {downloads.length ? <ul className="grid gap-2 sm:grid-cols-2">{downloads.map(([target, url]) => <li key={target}>
        <a href={url} className={`${button} w-full justify-start`}><Download className="size-4" aria-hidden />{targetNames[target] ?? target}</a></li>)}</ul>
        : <p className="text-sm text-muted">Download links aren’t available on this server yet. Use the one-liner instead.</p>}
      <CodeBlock text={invite.inviteCode} label="invite code" />
    </div> },
    { value: "docker", label: "Docker", content: <div className="space-y-3">
      <p className="text-sm text-muted">Best for always-on servers and NAS boxes.</p>
      <CodeBlock text={invite.commands.docker} label="Docker command" />
    </div> },
  ].filter((t) => t.value !== "docker" || invite.commands.docker);
  return <div className="space-y-4">
    <Tabs label={`Install ${workerName}`} tabs={tabs} value={tab} onValueChange={(v) => setPlatform(v as typeof platform)} />
    <div className="rounded-xl bg-bg/40 p-3">
      <p className="text-xs font-bold uppercase tracking-wide text-faint">Invite code</p>
      <p className="mt-1 text-xs text-muted">Shown only once. It works as this worker’s password, so send it privately. To get a new one later, choose “New code” on the worker.</p>
      <div className="mt-2"><CodeBlock text={invite.inviteCode} label="invite code" /></div>
    </div>
  </div>;
}

function Steps({ online }: { online: boolean }) {
  const steps = ["Install", "It connects automatically", "It appears here"];
  return <ol className="flex flex-wrap gap-x-6 gap-y-2 text-sm" aria-label="Setup steps">{steps.map((label, i) => {
    return <li key={label} className="flex items-center gap-2">
      <span className={`grid size-6 place-items-center rounded-full text-xs font-bold ${online ? "bg-action text-action-ink" : "bg-elevated text-muted"}`}>{online ? <Check className="size-3.5" aria-hidden /> : i + 1}</span>
      <span className={online ? "font-semibold" : "text-muted"}>{label}</span></li>;
  })}</ol>;
}

type Target = { worker: WorkerView; invite: Invite } | null;

function AddWorkerDialog({ open, onOpenChange, workers, onChanged, target }: {
  open: boolean; onOpenChange: (open: boolean) => void; workers: WorkerView[]; onChanged: () => Promise<void>; target: Target;
}) {
  const [created, setCreated] = React.useState<Target>(null);
  const shown = target ?? created;
  const live = shown ? workers.find((w) => w.id === shown.worker.id) : undefined;
  const online = !!live?.online && !target;
  const title = target ? `New code for ${target.worker.name}` : created ? "Send this to your volunteer" : "Add a worker";
  return <Dialog open={open} onOpenChange={(o) => { if (!o) setCreated(null); onOpenChange(o); }} title={title} variant="sheet" className="sm:max-w-xl">
    {open && <AddWorkerBody workers={workers} onChanged={onChanged} target={target} created={created} setCreated={setCreated}
      shown={shown} online={online} close={() => { setCreated(null); onOpenChange(false); }} />}
  </Dialog>;
}

function AddWorkerBody({ workers, onChanged, target, created, setCreated, shown, online, close }: {
  workers: WorkerView[]; onChanged: () => Promise<void>; target: Target; created: Target; setCreated: (value: Target) => void;
  shown: Target; online: boolean; close: () => void;
}) {
  const [name, setName] = React.useState(() => defaultWorkerName(workers.map((w) => w.name)));
  const [busy, setBusy] = React.useState(false);
  const [error, setError] = React.useState("");
  const submit = async (event: React.FormEvent) => {
    event.preventDefault();
    if (!name.trim() || busy) return;
    setBusy(true); setError("");
    try {
      const out = await createWorker(name.trim(), { acquisition: true, analysis: true });
      if (!out.invite) throw new Error("The server didn’t return an install code. Create a new code from the worker card.");
      setCreated({ worker: out.worker, invite: out.invite });
      await onChanged();
    } catch (failure) { setError(errorText(failure)); } finally { setBusy(false); }
  };
  return <>
    {shown ? <div className="space-y-5">
      {online ? <div role="status" className="flex items-center gap-3 rounded-2xl bg-action/15 p-4 text-action">
        <CheckCircle2 className="size-8 animate-[pulse_1.2s_ease-out_2]" aria-hidden />
        <div><p className="font-bold">{shown.worker.name} is online!</p><p className="text-sm text-fg/80">It’s ready to take jobs.</p></div></div>
        : <>
          <InvitePanel invite={shown.invite} workerName={shown.worker.name} />
          {!target && <div className="space-y-3 border-t border-line/40 pt-4"><Steps online={false} />
            <p role="status" className="flex items-center gap-2 text-sm text-muted"><Loader2 className="size-4 animate-spin" aria-hidden />Waiting for {shown.worker.name} to connect…</p></div>}
        </>}
      {!target && <p className="text-sm text-muted">To help with downloads it needs a plugin too, which its owner adds on that computer. Mint never installs one there.</p>}
      <div className="flex justify-end"><button type="button" className={online ? primary : button} onClick={close}>{online ? "Done" : "Close"}</button></div>
    </div> : <form onSubmit={(e) => void submit(e)} className="space-y-4">
      <p className="text-sm text-muted">A worker is another computer that lends Mint its bandwidth and CPU. Name it so you can tell it apart later.</p>
      <label className="block text-[11px] font-bold uppercase tracking-[.12em] text-muted">Worker name
        <input className={`${input} mt-2 text-base font-normal normal-case tracking-normal`} value={name} maxLength={60} onChange={(e) => setName(e.target.value)} autoComplete="off" />
      </label>
      {error && <p role="alert" className="text-sm text-danger">{error}</p>}
      <div className="flex justify-end gap-2">
        <button type="button" className={button} onClick={close}>Cancel</button>
        <button type="submit" className={primary} disabled={busy || !name.trim()}>{busy && <Loader2 className="size-4 animate-spin" aria-hidden />}Create &amp; get install code</button>
      </div>
    </form>}
  </>;
}

function EmptyState({ onAdd }: { onAdd: () => void }) {
  return <section className="rounded-3xl border border-dashed border-line/70 bg-surface/40 p-8 text-center sm:p-12">
    <span className="mx-auto grid size-16 place-items-center rounded-2xl bg-action/15 text-action"><Users className="size-8" aria-hidden /></span>
    <h2 className="mt-5 text-2xl font-extrabold tracking-tight">Get friends’ computers to help</h2>
    <p className="mx-auto mt-2 max-w-lg text-sm text-muted sm:text-base">Volunteer workers download songs and analyse audio on their own machines, so your server stays light and your library grows faster.</p>
    <button type="button" className={`${primary} mt-6`} onClick={onAdd}><Plus className="size-4" aria-hidden />Add your first worker</button>
    <Privacy className="mx-auto mt-8 max-w-xl text-left" />
  </section>;
}

function Privacy({ className = "" }: { className?: string }) {
  return <details className={`group rounded-2xl border border-line/50 bg-surface/60 p-4 ${className}`}>
    <summary className={`flex min-h-11 cursor-pointer items-center gap-2 rounded-lg text-sm font-semibold ${focus}`}><Info className="size-4 text-muted" aria-hidden />What can a worker see?</summary>
    <ul className="mt-2 list-disc space-y-1.5 pl-6 text-sm text-muted">
      <li>Workers never see member accounts, playlists, likes or any private data.</li>
      <li>Downloads use plugins that the volunteer installed. Sign-ins for them stay on that computer.</li>
      <li>Nobody is told who asked for a song.</li>
      <li>Downloaded audio is validated by this server before it’s added to the library.</li>
      <li>Analysis workers do receive library audio files so they can measure them. Only enable analysis for people you trust.</li>
    </ul>
  </details>;
}

function WorkersAdmin() {
  const { data, error, loading, reload } = usePool(5000);
  const [page, setPage] = React.useState<SourceStatsPage | null>(null);
  // Only a help beside each plugin, so without them the page is complete too.
  React.useEffect(() => { void mintRequest("/api/admin/sources/stats?days=30").then((body) => setPage(sourceStats(body)), () => undefined); }, []);
  const now = useNow();
  const { showToast } = useToast();
  const [busyId, setBusyId] = React.useState("");
  const [adding, setAdding] = React.useState(false);
  const [rotated, setRotated] = React.useState<{ worker: WorkerView; invite: Invite } | null>(null);
  const [rename, setRename] = React.useState<WorkerView | null>(null);
  const [renameText, setRenameText] = React.useState("");
  const [remove, setRemove] = React.useState<WorkerView | null>(null);
  const reloadAll = React.useCallback(async () => { await reload(); }, [reload]);

  const run = async (worker: WorkerView, task: () => Promise<void>, done?: string) => {
    setBusyId(worker.id);
    try { await task(); await reload(); if (done) showToast(done, "success"); }
    catch (failure) { showToast(errorText(failure), "error"); }
    finally { setBusyId(""); }
  };
  const patch = (worker: WorkerView, p: WorkerPatch, done?: string) => run(worker, async () => { await patchWorker(worker.id, p); }, done);
  const rotate = (worker: WorkerView) => run(worker, async () => {
    const out = await patchWorker(worker.id, { rotateToken: true });
    if (!out.invite) throw new Error("The server didn’t return a new code.");
    setRotated({ worker, invite: out.invite });
  });

  return <section className="mx-auto max-w-5xl space-y-6 pb-16">
    <AdminHeader icon={Cpu} title="Workers" description="Volunteer computers that help download and analyse music. Mint stays in charge and checks everything they send."
      actions={<button type="button" className={primary} onClick={() => setAdding(true)}><Plus className="size-4" aria-hidden />Add a worker</button>} />

    {loading && !data && <LoadingState />}
    {error && <div role="alert" className="flex flex-wrap items-center justify-between gap-3 rounded-2xl border border-warn/40 bg-warn/10 p-4 text-sm text-warn">
      <span className="flex items-center gap-2"><AlertTriangle className="size-4 shrink-0" aria-hidden />{error}{data && " Showing the last update."}</span>
      <button type="button" className={button} onClick={() => void reload()}><RefreshCw className="size-4" aria-hidden />Retry</button></div>}

    {data && (data.workers.length === 0 ? <EmptyState onAdd={() => setAdding(true)} /> : <>
      <PoolSummary data={data} />
      <div className="flex items-center gap-1.5 text-xs text-faint"><span className="size-1.5 animate-pulse rounded-full bg-action" aria-hidden />Live · refreshes every few seconds</div>
      <ul className="grid gap-4 md:grid-cols-2">{data.workers.map((worker) =>
        <WorkerCard key={worker.id} worker={worker} page={page} latest={data.latestWorkerVersion} now={now} busy={busyId === worker.id}
          onPatch={(p) => void patch(worker, p)} onRename={() => { setRename(worker); setRenameText(worker.name); }}
          onRotate={() => void rotate(worker)} onRemove={() => setRemove(worker)} />)}</ul>
      {data.workers.some(({ plugins }) => plugins.length > 0) && <p className="text-sm text-muted">Numbers are from the last 30 days. <Link href="/app/manage?tab=sources" className="rounded font-semibold text-fg underline underline-offset-4 hover:no-underline">Compare them with this server’s own sources</Link></p>}
    </>)}
    {data && <PoolSettings data={data} onChanged={reloadAll} />}
    {data && data.workers.length > 0 && <Privacy />}

    {data && <AddWorkerDialog open={adding} onOpenChange={setAdding} workers={data.workers} onChanged={reloadAll} target={null} />}
    {data && <AddWorkerDialog open={!!rotated} onOpenChange={(o) => { if (!o) setRotated(null); }} workers={data.workers} onChanged={reloadAll} target={rotated} />}

    <Dialog open={!!rename} onOpenChange={(o) => { if (!o) setRename(null); }} title="Rename worker">
      <form className="space-y-4" onSubmit={(e) => { e.preventDefault(); const w = rename; if (!w || !renameText.trim()) return; setRename(null); void patch(w, { name: renameText.trim() }, "Worker renamed"); }}>
        <input className={input} value={renameText} maxLength={60} onChange={(e) => setRenameText(e.target.value)} aria-label="Worker name" autoComplete="off" />
        <div className="flex justify-end gap-2"><button type="button" className={button} onClick={() => setRename(null)}>Cancel</button>
          <button type="submit" className={primary} disabled={!renameText.trim()}>Save</button></div>
      </form>
    </Dialog>
    <Dialog open={!!remove} onOpenChange={(o) => { if (!o) setRemove(null); }} title={`Remove ${remove?.name ?? "worker"}?`}>
      <p className="text-sm text-muted">Its code stops working immediately and any job it holds goes back to the queue. Songs it already delivered stay in your library.</p>
      <div className="mt-6 flex justify-end gap-2"><button type="button" className={button} onClick={() => setRemove(null)}>Cancel</button>
        <button type="button" className={dangerFill}
          onClick={() => { const w = remove; setRemove(null); if (w) void run(w, async () => { await deleteWorker(w.id); }, "Worker removed"); }}><Trash2 className="size-4" aria-hidden />Remove worker</button></div>
    </Dialog>
  </section>;
}
