"use client";

import * as React from "react";
import clsx from "clsx";
import { Bug, Check, CheckCircle2, ChevronDown, Disc3, Flag, Loader2, MessageSquare, Mic2, RotateCcw, Volume2, type LucideIcon } from "lucide-react";
import { useToast } from "@/components/ui/toast";
import { timeAgo } from "@/lib/format";
import { issueCategoryLabel, ISSUE_CATEGORIES, type IssueCategory, type IssueReportView } from "@/lib/issue-report-model";
import { useAdminActions } from "@/lib/browser-actions";
import type { BrowserUser } from "./auth-api";

type Reports = { open: IssueReportView[]; resolved: IssueReportView[]; openCount: number };
type View = "open" | "resolved";

import { AdminHeader, Badge, focus, primary, secondary } from "./stations-admin/shared";

const categoryStyle: Record<IssueCategory, { icon: LucideIcon; tone: string }> = {
  playback: { icon: Volume2, tone: "bg-warn/15 text-warn" },
  lyrics: { icon: Mic2, tone: "bg-elevated text-fg" },
  "music-info": { icon: Disc3, tone: "bg-action/15 text-action" },
  app: { icon: Bug, tone: "bg-danger/15 text-danger" },
  other: { icon: MessageSquare, tone: "bg-elevated text-muted" },
};
const shortLabel: Record<IssueCategory, string> = { playback: "Playback", lyrics: "Lyrics", "music-info": "Song info", app: "App", other: "Other" };

async function call<T>(path: string, post = false): Promise<T> {
  const response = await fetch(path, { method: post ? "POST" : "GET", credentials: "same-origin", mode: "cors", cache: "no-store",
    ...(post ? { headers: { "content-type": "application/json" }, body: "{}" } : {}) });
  if (response.status === 401) window.dispatchEvent(new Event("mint:session-expired"));
  if (!response.ok) {
    const body = await response.json().catch(() => null) as { error?: string } | null;
    throw new Error(body?.error ?? `Request failed (${response.status})`);
  }
  return await response.json() as T;
}

export function BrowserReportsAdmin({ user }: { user: BrowserUser }) {
  if (user.role !== "admin") return <section><h1 className="text-3xl font-bold">Reports</h1>
    <p role="alert" className="mt-4 text-warn">An administrator account is required for this page.</p></section>;
  return <ReportsAdmin />;
}

function ReportsAdmin() {
  const { showToast } = useToast();
  const [data, setData] = React.useState<Reports | null>(null);
  const [error, setError] = React.useState("");
  const [view, setView] = React.useState<View>("open");
  const [category, setCategory] = React.useState<IssueCategory | "all">("all");
  const [busy, setBusy] = React.useState<Set<string>>(new Set());

  const load = React.useCallback(async () => {
    try { setData(await call<Reports>("/api/admin/issue-reports")); setError(""); }
    catch (failure) { setError(failure instanceof Error ? failure.message : "Reports couldn’t be loaded."); }
  }, []);
  React.useEffect(() => {
    const timer = window.setTimeout(() => void load(), 0);
    const refresh = () => { if (document.visibilityState === "visible") void load(); };
    window.addEventListener("focus", refresh);
    document.addEventListener("visibilitychange", refresh);
    return () => { window.clearTimeout(timer); window.removeEventListener("focus", refresh); document.removeEventListener("visibilitychange", refresh); };
  }, [load]);

  const change = async (report: IssueReportView, resolve: boolean, quiet = false) => {
    setBusy((set) => new Set(set).add(report.id));
    try {
      await call(`/api/admin/issue-reports/${encodeURIComponent(report.id)}/${resolve ? "resolve" : "reopen"}`, true);
      await load();
      if (!quiet) showToast(resolve ? "Marked as resolved" : "Moved back to open", "success",
        { label: "Undo", onAction: () => void change(report, !resolve, true) });
    } catch (failure) {
      showToast(failure instanceof Error ? failure.message : "That report couldn’t be updated.", "error");
    } finally {
      setBusy((set) => { const next = new Set(set); next.delete(report.id); return next; });
    }
  };

  const list = data ? (view === "open" ? data.open : data.resolved) : [];
  const counts = new Map<IssueCategory, number>();
  for (const report of list) counts.set(report.category, (counts.get(report.category) ?? 0) + 1);
  const shown = category === "all" ? list : list.filter((report) => report.category === category);
  const activeCategory = category !== "all" && !counts.has(category) ? "all" : category;

  return <section className="mx-auto max-w-4xl pb-16">
    <AdminHeader icon={Flag} title="Reports" description="Problems your listeners flagged from the player, search and settings. Fix them, then mark them resolved.">
      {data && <>
        <Badge tone={data.openCount ? "warn" : "action"}>{data.openCount ? `${data.openCount} open` : "All caught up"}</Badge>
        {!!data.resolved.length && <Badge>{data.resolved.length} recently resolved</Badge>}
      </>}
    </AdminHeader>

    {error && <p role="alert" className="mt-6 flex flex-wrap items-center gap-3 text-sm text-danger">{error}
      <button type="button" className={secondary} onClick={() => void load()}>Try again</button></p>}
    {!data && !error && <div className="mt-6 space-y-3" aria-busy aria-label="Loading reports">
      {[0, 1, 2].map((key) => <div key={key} className="h-32 animate-pulse rounded-2xl bg-surface/70" />)}</div>}

    {data && <>
      <div className="mt-6 flex flex-wrap items-center justify-between gap-3">
        <div role="tablist" aria-label="Report status" className="inline-flex rounded-full bg-surface p-1 ring-1 ring-line/50">
          {(["open", "resolved"] as const).map((id) => <button key={id} role="tab" type="button" aria-selected={view === id}
            onClick={() => { setView(id); setCategory("all"); }}
            className={clsx("min-h-11 rounded-full px-4 text-sm font-semibold transition", focus, view === id ? "bg-elevated text-fg shadow" : "text-muted hover:text-fg")}>
            {id === "open" ? `Open${data.openCount ? ` · ${data.openCount}` : ""}` : "Resolved"}</button>)}
        </div>
        {counts.size > 1 && <div className="flex flex-wrap gap-1.5" role="group" aria-label="Filter by type">
          {(["all", ...ISSUE_CATEGORIES.map((item) => item.value).filter((id) => counts.has(id))] as const).map((id) => <button key={id} type="button"
            aria-pressed={activeCategory === id} onClick={() => setCategory(id)}
            className={clsx("min-h-11 rounded-full px-3 text-xs font-semibold transition", focus, activeCategory === id ? "bg-fg text-bg" : "bg-elevated text-muted hover:text-fg")}>
            {id === "all" ? `All · ${list.length}` : `${shortLabel[id]} · ${counts.get(id)}`}</button>)}
        </div>}
      </div>

      {shown.length === 0 ? <div className="mt-6 grid place-items-center rounded-2xl border border-dashed border-line/60 px-6 py-16 text-center">
        <span className="grid size-14 place-items-center rounded-full bg-action/15 text-action"><CheckCircle2 className="size-7" aria-hidden /></span>
        <h2 className="mt-4 text-lg font-bold">{view === "open" ? "Nothing to fix" : "No resolved reports yet"}</h2>
        <p className="mt-1 max-w-sm text-sm text-muted">{view === "open"
          ? "When a listener reports a bad song, wrong lyrics or an app problem it will show up here."
          : "Reports you mark as resolved are kept here for reference."}</p>
      </div> : <ul className="mt-6 space-y-3">
        {shown.map((report) => <ReportCard key={report.id} report={report} pending={busy.has(report.id)} onChange={(resolve) => void change(report, resolve)} />)}
      </ul>}
      {view === "resolved" && data.resolved.length >= 25 && <p className="mt-4 text-center text-xs text-faint">Showing the 25 most recently resolved reports.</p>}
    </>}
  </section>;
}

function ReportCard({ report, pending, onChange }: { report: IssueReportView; pending: boolean; onChange: (resolve: boolean) => void }) {
  const [expanded, setExpanded] = React.useState(false);
  const style = categoryStyle[report.category] ?? categoryStyle.other;
  const Icon = style.icon;
  const long = report.message.length > 280 || report.message.split("\n").length > 4;
  const resolved = report.status === "resolved";
  const admin = useAdminActions();
  const name = report.reporter?.name ?? "Deleted account";
  return <li className={clsx("rounded-2xl border border-line/50 bg-surface/60 p-4 transition sm:p-5", resolved && "opacity-80")}>
    <div className="flex items-start gap-3 sm:gap-4">
      <span className={clsx("grid size-11 shrink-0 place-items-center rounded-xl", style.tone)}><Icon className="size-5" aria-hidden /></span>
      <div className="min-w-0 flex-1">
        <div className="flex flex-wrap items-baseline justify-between gap-x-3">
          <h2 className="text-[15px] font-bold">{issueCategoryLabel(report.category)}</h2>
          <time dateTime={report.createdAt} title={new Date(report.createdAt).toLocaleString()} className="text-xs text-muted">{timeAgo(report.createdAt)}</time>
        </div>
        <p className="mt-0.5 flex items-center gap-2 text-xs text-muted">
          <span aria-hidden className="grid size-5 place-items-center rounded-full bg-elevated text-[10px] font-bold text-fg">{(name[0] ?? "?").toUpperCase()}</span>
          <span className="truncate"><span className="font-semibold text-fg">{name}</span>{report.reporter && <> · {report.reporter.email}</>}</span>
        </p>
        {report.context && <p className="mt-3 inline-flex max-w-full items-center gap-2 rounded-lg bg-bg/60 px-3 py-1.5 text-sm ring-1 ring-line/50">
          <span className="shrink-0 text-xs font-bold uppercase tracking-wider text-muted">About</span><span className="truncate font-semibold">{report.context}</span></p>}
        <p className={clsx("mt-3 whitespace-pre-wrap break-words text-sm leading-relaxed", !expanded && long && "line-clamp-4")}>{report.message}</p>
        {long && <button type="button" onClick={() => setExpanded(!expanded)} aria-expanded={expanded}
          className={clsx("mt-1 inline-flex min-h-11 items-center gap-1 rounded-full text-xs font-semibold text-muted hover:text-fg", focus)}>
          {expanded ? "Show less" : "Show more"}<ChevronDown className={clsx("size-3.5 transition", expanded && "rotate-180")} aria-hidden /></button>}
        <div className="mt-3 flex flex-wrap items-center justify-between gap-3">
          {resolved ? <p className="flex items-center gap-1.5 text-xs text-muted"><Check className="size-3.5 text-action" aria-hidden />
            Resolved{report.resolvedBy ? ` by ${report.resolvedBy}` : ""}{report.resolvedAt ? ` · ${timeAgo(report.resolvedAt)}` : ""}</p> : report.trackId && admin ? <button type="button" className={secondary} onClick={() => admin.versions({ id: report.trackId!, title: report.context ?? "This song" })}>
              <Disc3 className="size-4" aria-hidden />Pick another version</button> : <span />}
          <button type="button" disabled={pending} onClick={() => onChange(!resolved)} className={resolved ? secondary : primary}>
            {pending ? <Loader2 className="size-4 animate-spin" aria-hidden /> : resolved ? <RotateCcw className="size-4" aria-hidden /> : <Check className="size-4" aria-hidden />}
            {resolved ? "Reopen" : "Mark resolved"}</button>
        </div>
      </div>
    </div>
  </li>;
}
