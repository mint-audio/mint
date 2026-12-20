"use client";

import * as React from "react";
import { Gift, Loader2 } from "lucide-react";
import { Switch } from "@/components/ui/interactive";
import { useToast } from "@/components/ui/toast";
import { timeAgo } from "@/lib/format";
import type { BrowserUser } from "./auth-api";
import { fetchWrappedAdmin, runWrapped, setWrappedAuto, type WrappedAdmin } from "./wrapped-api";
import { calendarDate } from "@mint/client/wrapped";

import { AdminHeader, dangerFill, focus, primary, secondary } from "./stations-admin/shared";

const field = `min-h-11 rounded-xl bg-elevated px-3 text-sm text-fg ring-1 ring-line/60 ${focus}`;
const description = "Every member’s year in music, built from their listening and delivered with a playlist of their top songs.";

export function BrowserWrappedAdmin({ user }: { user: BrowserUser }) {
  if (user.role !== "admin") return <section><h1 className="text-3xl font-bold">Wrapped</h1>
    <p role="alert" className="mt-4 text-warn">An administrator account is required for this page.</p></section>;
  return <WrappedAdminPage />;
}

function WrappedAdminPage() {
  const { showToast } = useToast();
  const [data, setData] = React.useState<WrappedAdmin | null>(null);
  const [error, setError] = React.useState("");
  const [busy, setBusy] = React.useState(false);
  const [custom, setCustom] = React.useState(false);
  const [from, setFrom] = React.useState("");
  const [through, setThrough] = React.useState("");
  const [confirmReset, setConfirmReset] = React.useState(false);

  const load = React.useCallback(async () => {
    try { setData(await fetchWrappedAdmin()); setError(""); }
    catch (failure) { setError(failure instanceof Error ? failure.message : "Wrapped couldn’t be loaded."); }
  }, []);
  React.useEffect(() => { const timer = window.setTimeout(() => void load(), 0); return () => window.clearTimeout(timer); }, [load]);
  const running = data?.running ?? false;
  React.useEffect(() => {
    if (!running) return undefined;
    const timer = window.setInterval(() => void load(), 3000);
    return () => window.clearInterval(timer);
  }, [running, load]);

  const act = async (action: "build" | "deliver" | "reset") => {
    if (busy || !data) return;
    setBusy(true);
    try {
      const window_ = custom && from && through ? { from, through } : {};
      const result = await runWrapped({ action, year: data.schedule.year, ...(action === "reset" ? {} : window_) });
      showToast(action === "reset" ? `Removed ${result.removed ?? 0} Wrapped reports.` : action === "build" ? "Building Wrapped reports…" : "Delivering Wrapped…");
      setConfirmReset(false);
      await load();
    } catch (failure) {
      showToast(failure instanceof Error ? failure.message : "That didn’t work.");
    } finally { setBusy(false); }
  };
  const toggle = async () => {
    if (!data || busy) return;
    setBusy(true);
    try { await setWrappedAuto(!data.settings.autoEnabled); await load(); }
    catch (failure) { showToast(failure instanceof Error ? failure.message : "Couldn’t save the setting."); }
    finally { setBusy(false); }
  };

  if (error || !data) return <section className="mx-auto max-w-5xl space-y-6 pb-16"><AdminHeader icon={Gift} title="Wrapped" description={description} />
    {error ? <p role="alert" className="text-danger">{error}</p> : <p className="flex items-center gap-2 text-muted" role="status"><Loader2 className="size-4 animate-spin" aria-hidden />Loading…</p>}</section>;
  const { schedule, counts, settings } = data;
  const date = (value: string) => calendarDate(value, { month: "long", day: "numeric" });
  const tiles: [string, number][] = [["Members", counts.members], ["Built", counts.ready], ["Too little listening", counts.empty], ["Delivered", counts.delivered]];
  return <section className="mx-auto max-w-5xl pb-16">
    <AdminHeader icon={Gift} title={`Wrapped ${schedule.year}`} description={description} />
    <p className="mt-6 max-w-prose text-muted">Uses listening from {date(schedule.from)} through {date(schedule.through)}. Reports are built from {date(schedule.buildOn)} and delivered to every member on {date(schedule.deliverOn)}, with a “Your Top Songs {schedule.year}” playlist. Anyone who started later gets theirs once they have played 25 songs.</p>

    <div className="mt-6 flex items-center justify-between gap-4 rounded-2xl border border-line/50 bg-surface p-4">
      <div><p className="font-semibold">Run automatically every year</p>
        <p className="text-sm text-muted">Turn off to stop the {date(schedule.buildOn)} build and {date(schedule.deliverOn)} delivery.</p></div>
      <Switch label="Run Wrapped automatically every year" checked={settings.autoEnabled} disabled={busy} onCheckedChange={() => void toggle()} />
    </div>

    <dl className="mt-4 grid grid-cols-2 gap-3 sm:grid-cols-4">
      {tiles.map(([label, value]) => <div key={label} className="rounded-2xl border border-line/50 bg-surface p-4">
        <dt className="text-xs text-muted">{label}</dt><dd className="text-2xl font-bold tabular-nums">{value}</dd></div>)}
    </dl>

    <div className="mt-6 flex flex-wrap items-center gap-3">
      <button type="button" className={primary} disabled={busy || running} onClick={() => void act("build")}>
        {running ? <Loader2 aria-hidden className="size-4 animate-spin" /> : null}{running ? "Working…" : "Build reports"}</button>
      <button type="button" className={secondary} disabled={busy || running} onClick={() => void act("deliver")}>Build and deliver now</button>
      <button type="button" className={secondary} disabled={busy || running} onClick={() => setConfirmReset(true)}>Reset {schedule.year}</button>
    </div>
    {confirmReset ? <div role="alert" className="mt-3 flex flex-wrap items-center gap-3 rounded-2xl bg-danger/10 p-4 text-sm">
      <span className="min-w-0 flex-1">Delete every {schedule.year} Wrapped report and its delivered playlist?</span>
      <button type="button" className={secondary} onClick={() => setConfirmReset(false)}>Cancel</button>
      <button type="button" className={dangerFill} disabled={busy} onClick={() => void act("reset")}>Delete</button>
    </div> : null}

    <div className="mt-6"><Switch showLabel checked={custom} onCheckedChange={setCustom} label="Use a custom listening window (for testing)" /></div>
    {custom ? <div className="mt-3 flex flex-wrap items-center gap-3">
      <label className="text-sm text-muted">From <input type="date" value={from} onChange={(event) => setFrom(event.target.value)} className={`${field} ml-1`} /></label>
      <label className="text-sm text-muted">Through <input type="date" value={through} onChange={(event) => setThrough(event.target.value)} className={`${field} ml-1`} /></label>
      {!(from && through) ? <span className="text-xs text-muted">Set both dates, or the standard window is used.</span> : null}
    </div> : null}
    <p className="mt-6 text-sm text-muted" role="status">{running ? "A run is in progress…" : data.lastRun ? `Last run ${timeAgo(data.lastRun.at)}${data.lastRun.note ? ` — ${data.lastRun.note}` : ""}` : "No runs yet."}</p>
  </section>;
}
