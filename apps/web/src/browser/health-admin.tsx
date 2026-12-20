import { useCallback, useEffect, useMemo, useState, type ReactNode } from "react";
import { Activity, AlertTriangle, CheckCircle2, ChevronDown, ClipboardCopy, EyeOff, Globe, HeartPulse, Loader2, RotateCcw, Server, Smartphone, Waypoints, Wrench } from "lucide-react";
import { useToast } from "@/components/ui/toast";
import { Menu } from "@/components/ui/interactive";
import type { BrowserUser } from "./auth-api";
import { formatBytes } from "@/lib/format";
import { ago as since, appLines, pluginLines, serverProblems, type Backup, type Server as ServerState, type Storage } from "./server-health";
import { useAdminActions } from "@/lib/browser-actions";
import { songUsage, type SongUsage } from "./song-admin";
import Link from "./link";
import { AdminHeader, focus, iconButton, panel, primary, secondary } from "./stations-admin/shared";

type Status = "open" | "resolved" | "ignored";
type Issue = {
  id: string; app: string; kind: "crash" | "error" | "request" | "job" | "notice"; /** Missing from older servers. */ critical?: boolean; title: string; stack: string; release: string | null;
  latest: { where?: string; /** Where a notice leads, on this site. */ link?: string; platform?: string; trail?: string[]; songs?: string[] }; events: number; users: number; status: Status; reopened: boolean;
  firstSeen: string; lastSeen: string; days: number[];
};
type Share = { listeners: number };
type Day = { day: string; errors: number; listeners: number; plays: number };
/** How often an answer from outside was already kept on the server, by sort, over the last days. */
type Cache = { days: number; kinds: { name: string; hits: number; misses: number; failed: number; refreshed: number }[] };
type Health = {
  /** These two are missing from older servers; null where the launcher doesn't run Mint. */
  backup?: Backup | null;
  server?: ServerState | null;
  /** Missing from older servers; null where no folder for downloads is set. */
  storage?: Storage | null;
  /** Missing from older servers. */
  cache?: Cache;
  release: string; days: Day[]; issues: Issue[];
  apps: { app: string; listeners: number; releases: (Share & { release: string })[]; platforms: (Share & { platform: string })[] }[];
  screens: { name: string; web: number; mobile: number }[];
  totals: { open: number; critical?: number; crashes: number; affected: number; listeners: number; members: number; songs: number };
};

const appLook: Record<string, { label: string; icon: typeof Globe }> = {
  web: { label: "Web", icon: Globe }, mobile: { label: "Mobile", icon: Smartphone }, server: { label: "Server", icon: Server },
  worker: { label: "Workers", icon: Wrench }, jobs: { label: "Song jobs", icon: Activity },
  sources: { label: "Sources", icon: Waypoints },
};
const look = (app: string) => appLook[app] ?? { label: app, icon: Activity };
const kinds: Record<Issue["kind"], string> = { crash: "Crash", error: "Error", request: "Failed request", job: "Failed job", notice: "Notice" };

async function call<T>(path = "", data?: object): Promise<T> {
  const response = await fetch(`/api/admin/health${path}`, { method: data ? "POST" : "GET", credentials: "same-origin", cache: "no-store",
    ...(data ? { headers: { "content-type": "application/json" }, body: JSON.stringify(data) } : {}) });
  if (response.status === 401) window.dispatchEvent(new Event("mint:session-expired"));
  const body = await response.json().catch(() => null) as T & { error?: string } | null;
  if (!response.ok || !body) throw new Error(body?.error ?? `Request failed (${response.status})`);
  return body;
}
const plural = (count: number, one: string) => `${count.toLocaleString()} ${count === 1 ? one : `${one}s`}`;
const dayName = (day: string) => new Date(`${day}T12:00:00`).toLocaleDateString(undefined, { month: "short", day: "numeric" });
const ago = (iso: string) => since(Date.parse(iso));

export function BrowserHealthAdmin({ user }: { user: BrowserUser }) {
  if (user.role !== "admin") return <section><h1 className="text-3xl font-bold">Health</h1>
    <p role="alert" className="mt-4 text-warn">An administrator account is required for this page.</p></section>;
  return <HealthAdmin />;
}

function HealthAdmin() {
  const { showToast } = useToast();
  const [data, setData] = useState<Health | null>(null);
  const [error, setError] = useState("");
  const [status, setStatus] = useState<Status>("open");
  const [app, setApp] = useState("all");
  const [picked, setPicked] = useState<ReadonlySet<string>>(new Set());
  const [busy, setBusy] = useState(false);
  const load = useCallback(() => call<Health>().then((next) => { setData(next); setError(""); }, (failure: unknown) => setError(failure instanceof Error ? failure.message : "Health couldn’t load.")), []);
  useEffect(() => {
    void load();
    const timer = window.setInterval(() => { if (document.visibilityState === "visible") void load(); }, 30_000);
    return () => window.clearInterval(timer);
  }, [load]);
  const listed = useMemo(() => (data?.issues ?? []).filter((issue) => issue.status === status), [data, status]);
  const apps = [...new Set(listed.map((issue) => issue.app))];
  const active = apps.includes(app) ? app : "all";
  const shown = active === "all" ? listed : listed.filter((issue) => issue.app === active);
  const chosen = shown.filter((issue) => picked.has(issue.id)).map((issue) => issue.id);

  const copy = async (ids: string[], short = false) => {
    setBusy(true);
    try {
      const { prompt, issues } = await call<{ prompt: string; issues: number }>("/prompt", { ids, short });
      await navigator.clipboard.writeText(prompt);
      showToast(`${short ? "Short prompt" : "Prompt"} copied with ${plural(issues, "issue")}`, "success");
    } catch (failure) { showToast(failure instanceof Error ? failure.message : "The prompt couldn’t be copied.", "error"); }
    finally { setBusy(false); }
  };
  const mark = async (ids: string[], next: Status) => {
    try { await call("/status", { ids, status: next }); setPicked(new Set()); showToast(next === "open" ? "Reopened" : next === "resolved" ? "Marked resolved" : "Ignored", "success"); }
    catch (failure) { showToast(failure instanceof Error ? failure.message : "Try again.", "error"); }
    void load();
  };
  const plan = async (tonight: boolean) => {
    try { await call("/update", { tonight }); } catch (failure) { showToast(failure instanceof Error ? failure.message : "Try again.", "error"); }
    await load();
  };
  const toggle = (id: string) => setPicked((old) => { const next = new Set(old); if (!next.delete(id)) next.add(id); return next; });

  return <section className="mx-auto max-w-6xl pb-16">
    <AdminHeader icon={HeartPulse} title="Health" className="z-10" tone={data?.totals.critical || data?.totals.crashes ? "danger" : "action"}
      description="What breaks and what gets used, across web, mobile, the server and workers. Reports stay on your server, without names, searches or addresses."
      actions={<CopyPrompt look={primary} label="Copy fix prompt" busy={busy} disabled={!data?.totals.open} onCopy={(short) => void copy([], short)} />} />
    {error && <p role="alert" className="mt-6 flex flex-wrap items-center gap-3 text-sm text-danger">{error}<button type="button" className={secondary} onClick={() => void load()}>Try again</button></p>}
    {!data && !error && <div aria-busy aria-label="Loading health" className="mt-6 grid gap-4 sm:grid-cols-4">{[0, 1, 2, 3].map((key) => <div key={key} className="h-28 animate-pulse rounded-2xl bg-surface/70" />)}</div>}
    {data && <>
      <ServerCard data={data} onPlan={plan} />
      <dl className="mt-3 grid grid-cols-2 gap-3 lg:grid-cols-4">
        <Stat label="Open issues" value={data.totals.open} note={data.totals.critical ? `${data.totals.critical.toLocaleString()} critical` : data.totals.crashes ? plural(data.totals.crashes, "crash").replace("crashs", "crashes") : "No crashes"} />
        <Stat label="People affected" value={data.totals.affected} note={`of ${data.totals.members} members`} />
        <Stat label="Listeners this week" value={data.totals.listeners} note={data.apps.map((item) => `${look(item.app).label} ${item.listeners}`).join(" · ") || "Counting from today"} />
        <Stat label="Songs ready" value={data.totals.songs} note={`Server ${data.release}`} />
      </dl>
      {data.storage && <StorageMeter storage={data.storage} />}
      {data.cache && <CacheMeter cache={data.cache} />}
      <div className="mt-4 grid gap-4 lg:grid-cols-3">
        <DayChart title="Errors" days={data.days} value={(day) => day.errors} unit="error" tone="var(--color-warn)" />
        <DayChart title="Listeners" days={data.days} value={(day) => day.listeners} unit="listener" peak />
        <DayChart title="Plays" days={data.days} value={(day) => day.plays} unit="play" />
      </div>

      <div className="mb-4 mt-10 flex flex-wrap items-center gap-3">
        <h2 className="mr-2 text-xl font-bold">Issues</h2>
        <div role="tablist" aria-label="Issue status" className="inline-flex rounded-full bg-surface p-1 ring-1 ring-line/50">{(["open", "resolved", "ignored"] as const).map((id) =>
          <button key={id} type="button" role="tab" aria-selected={status === id} onClick={() => { setStatus(id); setPicked(new Set()); }} className={`min-h-11 rounded-full px-4 text-sm font-semibold capitalize ${focus} ${status === id ? "bg-elevated text-fg shadow" : "text-muted hover:text-fg"}`}>{id}</button>)}</div>
        {apps.length > 1 && <div role="group" aria-label="Filter by app" className="flex flex-wrap gap-1.5">{["all", ...apps].map((id) =>
          <button key={id} type="button" aria-pressed={active === id} onClick={() => setApp(id)} className={`min-h-11 rounded-full px-3 text-xs font-semibold ${focus} ${active === id ? "bg-fg text-bg" : "bg-elevated text-muted hover:text-fg"}`}>{id === "all" ? "All" : look(id).label}</button>)}</div>}
        {chosen.length > 0 && <div className="ml-auto flex flex-wrap gap-2">
          <CopyPrompt look={secondary} label={`Copy prompt for ${chosen.length}`} busy={busy} onCopy={(short) => void copy(chosen, short)} />
          {status === "open" && <button type="button" className={secondary} onClick={() => void mark(chosen, "resolved")}><CheckCircle2 className="size-4" aria-hidden />Resolve</button>}</div>}
      </div>
      {shown.length ? <ul className="space-y-3">{shown.map((issue) => <IssueCard key={issue.id} issue={issue} picked={picked.has(issue.id)} onPick={() => toggle(issue.id)} busy={busy} onCopy={(short) => void copy([issue.id], short)} onMark={(next) => void mark([issue.id], next)} />)}</ul>
        : <div className="grid place-items-center rounded-2xl border border-dashed border-line/60 px-6 py-14 text-center"><CheckCircle2 className="size-10 text-action" aria-hidden />
          <p className="mt-3 font-bold">{status === "open" ? "Nothing is broken" : `No ${status} issues`}</p></div>}

      <div className="mt-10 grid gap-4 lg:grid-cols-2">
        <section className={panel} aria-labelledby="health-screens"><h2 id="health-screens" className="text-lg font-bold">Most used screens</h2><p className="text-sm text-muted">Opens in the last 7 days</p>
          {data.screens.length ? <ul className="mt-4 space-y-3">{data.screens.map((item) => { const total = item.web + item.mobile, most = data.screens[0]!.web + data.screens[0]!.mobile; return <li key={item.name} title={`Web ${item.web}, mobile ${item.mobile}`}>
            <span className="flex justify-between gap-3 text-sm"><span className="capitalize">{item.name.replace(/-/g, " ")}</span><span className="tabular-nums text-muted">{total.toLocaleString()}<span className="text-faint"> · web {item.web}, mobile {item.mobile}</span></span></span>
            <span className="mt-1 block h-2"><span className="block h-full rounded-r-[4px] bg-action" style={{ width: `${Math.max(1, total / most * 100)}%` }} /></span></li>; })}</ul> : <Empty />}</section>
        <section className={panel} aria-labelledby="health-apps"><h2 id="health-apps" className="text-lg font-bold">Apps in use</h2><p className="text-sm text-muted">Versions and devices in the last 7 days</p>
          {data.apps.length ? <ul className="mt-4 space-y-5">{data.apps.map((item) => { const { label, icon: Icon } = look(item.app); return <li key={item.app}><p className="flex items-center gap-2 font-semibold"><Icon className="size-4" aria-hidden />{label}<span className="font-normal text-muted">{plural(item.listeners, "listener")}</span></p>
            <p className="mt-2 flex flex-wrap gap-2 text-xs">{item.releases.map((entry) => <span key={entry.release} className="rounded-full bg-elevated px-2.5 py-1 font-mono">{entry.release || "unknown"} · {entry.listeners}</span>)}</p>
            <p className="mt-2 text-sm text-muted">{item.platforms.map((entry) => `${entry.platform} (${entry.listeners})`).join(", ")}</p></li>; })}</ul> : <Empty />}</section>
      </div>
    </>}
  </section>;
}

function StorageMeter({ storage: { total, free, songs, problem } }: { storage: Storage }) {
  const used = Math.max(0, total - free), music = Math.min(songs ?? 0, used);
  return <section aria-labelledby="health-storage" className="mt-3 rounded-2xl border border-line/50 bg-surface/60 p-5">
    <div className="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1"><h2 id="health-storage" className="font-bold">Storage</h2>
      <p className="text-sm tabular-nums text-muted"><strong className="text-fg">{formatBytes(free)} free</strong> of {formatBytes(total)}</p></div>
    <div aria-hidden className="mt-3 flex h-3 gap-0.5 overflow-hidden rounded-full bg-elevated">
      {[{ size: music, color: problem ? "var(--color-warn)" : "var(--color-action)" }, { size: used - music, color: "var(--color-faint)" }].map(({ size, color }) =>
        size > 0 && <span key={color} style={{ width: `${size / total * 100}%`, background: color }} />)}</div>
    <p className="mt-2 text-sm tabular-nums text-muted">{songs === null ? `${formatBytes(used)} used` : `Songs ${formatBytes(music)} · Everything else ${formatBytes(used - music)}`}</p>
    <UnusedSongs />
  </section>;
}

const share = (part: number, whole: number) => {
  const percent = whole ? part / whole * 100 : 0;
  // Never 100% while something was fetched.
  return `${(percent > 99 && part < whole ? Math.min(99.9, percent) : percent).toLocaleString(undefined, { maximumFractionDigits: 1 })}%`;
};

/** How much Mint answered from its own copies, and how much it had to ask others for. */
function CacheMeter({ cache: { days, kinds } }: { cache: Cache }) {
  const rows = kinds.map((kind) => ({ ...kind, asked: kind.misses + kind.failed })), sum = (pick: (row: typeof rows[number]) => number) => rows.reduce((total, row) => total + pick(row), 0);
  const hits = sum((row) => row.hits), asked = sum((row) => row.asked), total = hits + asked, refreshed = sum((row) => row.refreshed);
  return <section aria-labelledby="health-cache" className="mt-3 rounded-2xl border border-line/50 bg-surface/60 p-5">
    <div className="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1"><h2 id="health-cache" className="font-bold">Saved on this server</h2>
      <p className="text-sm text-muted">Last {days} days</p></div>
    {total ? <>
      <dl className="mt-3 flex flex-wrap gap-x-10 gap-y-3 tabular-nums">
        <div><dt className="text-sm text-muted">Cache hits</dt><dd><strong className="text-3xl font-extrabold">{share(hits, total)}</strong> <span className="text-sm text-muted">{hits.toLocaleString()}</span></dd></div>
        <div><dt className="text-sm text-muted">Cache misses</dt><dd><strong className="text-3xl font-extrabold">{share(asked, total)}</strong> <span className="text-sm text-muted">{asked.toLocaleString()}</span></dd></div>
      </dl>
      <table className="mt-4 w-full text-sm tabular-nums"><thead className="sr-only"><tr><th>Kind</th><th>Share of hits</th><th>Hits</th></tr></thead>
        <tbody>{rows.filter((row) => row.hits + row.asked).map((row) => <tr key={row.name} title={`${plural(row.misses, "fetch").replace("fetchs", "fetches")}, ${row.failed.toLocaleString()} failed, ${row.refreshed.toLocaleString()} refreshed ahead`}>
          <th scope="row" className="whitespace-nowrap py-1.5 pr-4 text-left font-medium">{row.name}</th>
          <td className="w-full"><span aria-hidden className="block h-2 overflow-hidden rounded-full bg-elevated"><span className="block h-full rounded-r-[4px] bg-action" style={{ width: `${row.hits / Math.max(1, row.hits + row.asked) * 100}%` }} /></span></td>
          <td className="whitespace-nowrap pl-4 text-right">{share(row.hits, row.hits + row.asked)}<span className="text-muted"> of {(row.hits + row.asked).toLocaleString()}</span></td></tr>)}</tbody></table>
      {refreshed > 0 && <p className="mt-3 text-sm text-muted">{refreshed.toLocaleString()} refreshed in the background, before anyone had to wait.</p>}
    </> : <p className="mt-3 text-sm text-muted">Nothing counted yet. This fills up as people listen.</p>}
  </section>;
}

/** Songs nobody played, liked or saved in their first month. The page loads again once they are gone. */
function UnusedSongs() {
  const admin = useAdminActions();
  const [unused, setUnused] = useState<SongUsage | null>(null);
  useEffect(() => {
    let active = true;
    void songUsage({ unused: true }).then((usage) => { if (active) setUnused(usage); }, () => undefined);
    return () => { active = false; };
  }, []);
  if (!admin || !unused?.songs) return null;
  return <div className="mt-3 flex flex-wrap items-center justify-between gap-3 border-t border-line/50 pt-3">
    <p className="text-sm text-muted"><strong className="text-fg">{plural(unused.songs, "unused song")}</strong> · {formatBytes(unused.bytes)}</p>
    <button type="button" className={secondary} onClick={() => admin.remove({ unused: true })}>Clear unused songs</button></div>;
}

/** One line on how the server is doing, or what needs attention, and the update that waits. */
function ServerCard({ data, onPlan }: { data: Health; onPlan: (tonight: boolean) => Promise<void> }) {
  const [busy, setBusy] = useState(false);
  const { server, backup } = data, update = server?.update;
  const problems = serverProblems(data), apps = [...appLines(server), ...pluginLines(server)];
  if (!server && !backup && !problems.length) return null;
  const at = update?.at ? new Date(update.at).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" }) : "the quiet hour";
  const press = (tonight: boolean) => { setBusy(true); void onPlan(tonight).finally(() => setBusy(false)); };
  return <section aria-label="Server" className="mt-6 rounded-2xl border border-line/50 bg-surface/60 p-5">
    {problems.length ? <ul className="space-y-2">{problems.map((text) => <li key={text} className="flex items-start gap-2 text-sm text-warn"><AlertTriangle className="mt-0.5 size-4 shrink-0" aria-hidden />{text}</li>)}</ul>
      : <p className="flex flex-wrap items-center gap-x-2 gap-y-1"><CheckCircle2 className="size-5 text-action" aria-hidden /><strong>The server is working</strong>
        {backup?.lastAt && <span className="text-sm text-muted">Last backup {since(backup.lastAt)}</span>}</p>}
    {apps.map((text) => <p key={text} className="mt-2 text-sm text-muted">{text}</p>)}
    {update && <div className="mt-4 border-t border-line/40 pt-4"><div className="flex flex-wrap items-center justify-between gap-3">
      <div><h2 className="font-bold">{update.state === "installing" ? "Updating Mint" : "Update ready"}</h2>
        <p role="status" className="text-sm text-muted">{update.state === "installing" ? "Music may stop for a minute while Mint restarts."
          : update.state === "ready" ? `“Update tonight” installs it at ${at}. If it doesn’t work, Mint goes back by itself.` : `Installs tonight at ${at}.`}</p></div>
      {update.state === "ready" ? <button type="button" className={primary} disabled={busy} onClick={() => press(true)}>{server?.failedAt ? "Try again tonight" : "Update tonight"}</button>
        : update.state === "planned" && <button type="button" className={secondary} disabled={busy} onClick={() => press(false)}>Cancel</button>}</div>
      {update.changes.length > 0 && <details className="mt-3 text-sm"><summary className={`inline-flex min-h-11 w-fit cursor-pointer items-center rounded text-muted ${focus}`}>What’s new</summary>
        <ul className="mt-2 max-h-72 list-disc space-y-1 overflow-auto pl-5">{update.changes.map((change, key) => <li key={key} className="break-words">{change}</li>)}</ul></details>}
    </div>}
  </section>;
}

/** Copies the full prompt; the arrow offers the short one, for an agent that already knows Mint. */
function CopyPrompt({ look, label, busy, disabled, onCopy }: { look: string; label: string; busy: boolean; disabled?: boolean; onCopy: (short: boolean) => void }) {
  return <div className="inline-flex">
    <button type="button" className={`${look} rounded-r-none!`} disabled={busy || disabled} onClick={() => onCopy(false)}>
      {busy ? <Loader2 className="size-4 animate-spin" aria-hidden /> : <ClipboardCopy className="size-4" aria-hidden />}{label}</button>
    <Menu label="Choose a prompt" trigger={<ChevronDown className="size-4" aria-hidden />} triggerClassName={`${look} rounded-l-none! border-l border-current/20 px-3!`} disabled={busy || disabled}
      items={[{ label: "Short: just the errors", onSelect: () => onCopy(true) }, { label: "Full: errors with instructions", onSelect: () => onCopy(false) }]} />
  </div>;
}

const Empty = () => <p className="mt-6 text-sm text-muted">Nothing yet. This fills in as people open Mint.</p>;
const Stat = ({ label, value, note }: { label: string; value: number; note: string }) => <div className="rounded-2xl border border-line/50 bg-surface/60 p-5">
  <dt className="text-sm text-muted">{label}</dt><dd className="mt-1 text-3xl font-extrabold tracking-tight">{value.toLocaleString()}</dd><dd className="mt-1 break-words text-xs text-faint [overflow-wrap:anywhere]" title={note}>{note}</dd></div>;

/** Fourteen days of one measure. Hover, focus or tap a day for its value; the same numbers are in the table. */
function DayChart({ title, days, value, unit, peak, tone = "var(--color-action)" }: { title: string; days: Day[]; value: (day: Day) => number; unit: string; /** People are counted once a day, so days don’t add up. */ peak?: boolean; tone?: string }) {
  const [at, setAt] = useState<number | null>(null);
  const values = days.map(value), most = Math.max(1, ...values), total = values.reduce((sum, item) => sum + item, 0);
  const index = at ?? days.length - 1;
  return <figure className="rounded-2xl border border-line/50 bg-surface/60 p-5" onMouseLeave={() => setAt(null)}>
    <figcaption className="flex items-baseline justify-between gap-3"><span className="font-bold">{title}</span>
      <span aria-live="polite" className="text-sm tabular-nums text-muted">{days[index] && `${at === null ? "Today" : dayName(days[index].day)}: ${plural(values[index]!, unit)}`}</span></figcaption>
    <div className="mt-4 flex h-24 items-end border-b border-line/60">{days.map((day, key) => <button key={day.day} type="button" aria-label={`${dayName(day.day)}: ${plural(values[key]!, unit)}`}
      onMouseEnter={() => setAt(key)} onFocus={() => setAt(key)} onBlur={() => setAt(null)} onClick={() => setAt(key)} className={`flex h-full flex-1 items-end px-px ${focus}`}>
      <span className="mx-auto block w-full max-w-5 rounded-t-[4px] transition-opacity" style={{ height: values[key] ? `${Math.max(4, values[key] / most * 100)}%` : 0, background: tone, opacity: at === null || at === key ? 1 : .4 }} /></button>)}</div>
    <div aria-hidden className="mt-1.5 flex justify-between text-[11px] text-faint"><span>{days[0] && dayName(days[0].day)}</span><span>Today</span></div>
    <details className="mt-3 text-xs text-muted"><summary className={`flex min-h-11 cursor-pointer items-center rounded ${focus}`}>{peak ? `Most in a day: ${plural(Math.max(0, ...values), unit)}` : `${plural(total, unit)} in 14 days`}</summary>
      <table className="mt-2 w-full tabular-nums"><tbody>{days.map((day, key) => <tr key={day.day}><th scope="row" className="py-0.5 text-left font-normal">{dayName(day.day)}</th><td className="text-right">{values[key]!.toLocaleString()}</td></tr>)}</tbody></table></details>
  </figure>;
}

function IssueCard({ issue, picked, busy, onPick, onCopy, onMark }: { issue: Issue; picked: boolean; busy: boolean; onPick: () => void; onCopy: (short: boolean) => void; onMark: (status: Status) => void }) {
  const [open, setOpen] = useState(false);
  const { label, icon: Icon } = look(issue.app);
  const most = Math.max(1, ...issue.days);
  return <li className={`rounded-2xl border bg-surface/60 p-4 ${picked ? "border-action" : issue.critical && issue.status === "open" ? "border-danger/60" : "border-line/50"}`}>
    <div className="flex items-start gap-3">
      <input type="checkbox" checked={picked} onChange={onPick} aria-label={`Select ${issue.title}`} className="mt-1.5 size-5 shrink-0 accent-action" />
      <button type="button" aria-expanded={open} onClick={() => setOpen(!open)} className={`min-w-0 flex-1 rounded text-left ${focus}`}>
        <span className="flex flex-wrap items-center gap-2 text-xs font-semibold"><span className="inline-flex items-center gap-1.5 text-muted"><Icon className="size-3.5" aria-hidden />{label}</span>
          {issue.critical && <span className="inline-flex items-center gap-1 rounded-full bg-danger px-2 py-0.5 text-bg"><AlertTriangle className="size-3" aria-hidden />Critical</span>}<span className={`rounded-full px-2 py-0.5 ${issue.kind === "crash" ? "bg-danger/15 text-danger" : issue.kind === "notice" ? "bg-action/15 text-action" : "bg-warn/15 text-warn"}`}>{kinds[issue.kind]}</span>{issue.reopened && <span className="rounded-full bg-elevated px-2 py-0.5">Came back</span>}</span>
        <span className={`mt-1.5 block break-words font-semibold ${open ? "" : "line-clamp-2"}`}>{issue.title}</span>
        <span className="mt-1 block text-xs text-muted">{plural(issue.events, "time")}{issue.users > 0 && ` · ${issue.users === 1 ? "1 person" : `${issue.users} people`}`} · {ago(issue.lastSeen)}{issue.latest.where && ` · ${issue.latest.where}`}</span>
      </button>
      <span aria-hidden className="hidden h-9 w-24 shrink-0 items-end gap-0.5 sm:flex" title="Last 14 days">{issue.days.map((count, key) => <span key={key} className="flex-1 rounded-t-[2px] bg-warn" style={{ height: count ? `${Math.max(8, count / most * 100)}%` : 1, opacity: count ? 1 : .3 }} />)}</span>
      <button type="button" className={`${iconButton} -my-1.5`} aria-label={open ? "Hide details" : "Show details"} onClick={() => setOpen(!open)}><ChevronDown className={`size-4 transition ${open ? "rotate-180" : ""}`} aria-hidden /></button>
    </div>
    {issue.kind === "notice" && issue.latest.link?.startsWith("/app/") && <Link href={issue.latest.link} className={`${secondary} mt-3 sm:ml-8`}>Open {issue.latest.where?.split(" › ").at(-1) ?? "it"}</Link>}
    {open && <div className="mt-4 border-t border-line/40 pt-4 sm:pl-8">
      <dl className="grid gap-x-6 gap-y-2 text-sm sm:grid-cols-2">{([["First seen", ago(issue.firstSeen)], ["Release", issue.release ?? "Unknown"], ["Platform", issue.latest.platform]] as [string, ReactNode][]).filter(([, value]) => value).map(([name, value]) =>
        <div key={name} className="flex gap-2"><dt className="text-muted">{name}</dt><dd>{value}</dd></div>)}</dl>
      {!!issue.latest.trail?.length && <p className="mt-3 text-sm"><span className="text-muted">Just before: </span>{issue.latest.trail.map((step) => step.replace(/^screen:/, "")).join(" → ")}</p>}
      {!!issue.latest.songs?.length && <p className="mt-3 text-sm"><span className="text-muted">Latest songs: </span>{issue.latest.songs.join(", ")}</p>}
      {issue.stack && <pre className="mt-3 max-h-72 overflow-auto rounded-xl bg-bg/60 p-3 text-xs leading-relaxed text-muted">{issue.stack}</pre>}
      <div className="mt-4 flex flex-wrap gap-2">{issue.kind !== "notice" && <CopyPrompt look={secondary} label="Copy fix prompt" busy={busy} onCopy={onCopy} />}
        {issue.status === "open" ? <><button type="button" className={secondary} onClick={() => onMark("resolved")}><CheckCircle2 className="size-4" aria-hidden />Mark resolved</button>
          <button type="button" className={secondary} onClick={() => onMark("ignored")}><EyeOff className="size-4" aria-hidden />Ignore</button></> : <button type="button" className={secondary} onClick={() => onMark("open")}><RotateCcw className="size-4" aria-hidden />Reopen</button>}</div>
    </div>}
  </li>;
}
