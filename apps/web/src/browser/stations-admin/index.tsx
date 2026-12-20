import { useCallback, useEffect, useState } from "react";
import { ChevronDown, ChevronUp, Eye, EyeOff, Heart, Plus, Radio, RotateCcw, Sparkles, Trash2 } from "lucide-react";
import { stationKind } from "@mint/client/stations";
import { MintCover } from "@/components/app/mint-cover";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { useToast } from "@/components/ui/toast";
import type { BrowserUser } from "../auth-api";
import { stationStore } from "../stations-api";
import { AiPanel } from "./ai-panel";
import { StationBuilder } from "./builder";
import { AdminHeader, asError, Badge, call, focus, iconButton, primary, secondary, type AdminStation } from "./shared";

const GROUPS = "mint:admin:station-groups";
function remembered(): Record<string, boolean> {
  try { return JSON.parse(localStorage.getItem(GROUPS) ?? "{}") as Record<string, boolean>; } catch { return {}; }
}

export function BrowserStationsAdmin({ user }: { user: BrowserUser }) {
  if (user.role !== "admin") return <section><h1 className="text-3xl font-bold">Stations</h1>
    <p role="alert" className="mt-4 text-warn">An administrator account is required for this page.</p></section>;
  return <StationsAdmin />;
}

function StationsAdmin() {
  const { showToast } = useToast();
  const [stations, setStations] = useState<AdminStation[] | null>(null);
  const [error, setError] = useState("");
  const [view, setView] = useState<"list" | "ai">("list");
  const [editing, setEditing] = useState<{ id: string | null } | null>(null);
  const [deleting, setDeleting] = useState<AdminStation | null>(null);
  const load = useCallback(async () => {
    try { setStations((await call<{ stations: AdminStation[] }>()).stations); setError(""); } catch (failure) { setError(asError(failure).message); }
  }, []);
  useEffect(() => { void load(); }, [load]);
  const waiting = stations?.reduce((sum, station) => sum + station.waiting, 0) ?? 0;
  useEffect(() => {
    if (!waiting || editing) return;
    const timer = window.setInterval(() => { if (document.visibilityState === "visible") void load(); }, 8000);
    return () => window.clearInterval(timer);
  }, [waiting, editing, load]);
  const changed = () => { void load(); void stationStore.load(true); };
  const run = async (task: () => Promise<unknown>, done?: string) => {
    try { await task(); if (done) showToast(done, "success"); } catch (failure) { showToast(asError(failure).message, "error"); }
    changed();
  };
  const reorder = (station: AdminStation, step: number) => {
    const shelf = stations!.filter((item) => item.category === station.category);
    const other = shelf[shelf.indexOf(station) + step];
    if (!other) return;
    const next = [...stations!], a = next.indexOf(station), b = next.indexOf(other);
    [next[a], next[b]] = [other, station];
    setStations(next);
    void run(() => call("/order", "POST", { ids: next.map((item) => item.id) }));
  };
  const [toggled, setToggled] = useState<Record<string, boolean>>(remembered);
  const toggle = (shelf: string, open: boolean) => setToggled((current) => {
    const next = { ...current, [shelf]: open };
    try { localStorage.setItem(GROUPS, JSON.stringify(next)); } catch { /* Only remembered for convenience. */ }
    return next;
  });
  const shelves = [...new Set(stations?.map((station) => station.category))];
  if (editing) return <StationBuilder key={editing.id ?? "new"} id={editing.id} categories={shelves} onClose={() => setEditing(null)} onSaved={() => { setEditing(null); changed(); }} />;
  return <section className="mx-auto max-w-6xl pb-16">
    <AdminHeader icon={Radio} title="Stations" description="Radio, mixtapes and charts for everyone on Mint. Build one by hand, or let an AI design a set from what people play here."
      actions={stations && <div aria-hidden className="hidden gap-3 pr-2 lg:flex">{stations.filter((station) => station.kind !== "chart").slice(0, 3).map((station, key) =>
        <MintCover key={station.id} cover={station.cover} className={`w-28! shadow-floating ${["-rotate-6", "translate-y-2", "rotate-6"][key]}`} />)}</div>}>
      {stations && <>{[`${stations.filter((station) => station.published).length} published`, `${stations.filter((station) => !station.published).length} hidden`].map((item) => <Badge key={item}>{item}</Badge>)}
        {!!waiting && <Badge tone="action" pulse>Finding {waiting} songs</Badge>}</>}
    </AdminHeader>
    <div className="my-6 flex flex-wrap items-center justify-between gap-3">
      <div role="tablist" aria-label="Stations" className="inline-flex rounded-full bg-surface p-1 ring-1 ring-line/50">{([["list", "All stations", Radio], ["ai", "Build with AI", Sparkles]] as const).map(([id, label, Icon]) =>
        <button key={id} type="button" role="tab" aria-selected={view === id} onClick={() => setView(id)} className={`flex min-h-11 items-center gap-2 rounded-full px-4 text-sm font-semibold transition ${focus} ${view === id ? "bg-elevated text-fg shadow" : "text-muted hover:text-fg"}`}><Icon className="size-4" aria-hidden />{label}</button>)}</div>
      <button type="button" className={primary} onClick={() => setEditing({ id: null })}><Plus className="size-4" aria-hidden />New station</button>
    </div>
    {view === "ai" ? <AiPanel onAdded={() => { changed(); setView("list"); }} /> : <>
      {error && <p role="alert" className="flex flex-wrap items-center gap-3 text-sm text-danger">{error}<button type="button" className={secondary} onClick={() => void load()}>Try again</button></p>}
      {!stations && !error && <div aria-busy aria-label="Loading stations" className="space-y-3">{[0, 1, 2, 3].map((key) => <div key={key} className="h-24 animate-pulse rounded-2xl bg-surface/70" />)}</div>}
      {shelves.map((shelf) => { const items = stations!.filter((station) => station.category === shelf);
        // Groups Mint keeps up to date by itself start closed.
        const automatic = items.every((station) => station.automatic), open = toggled[shelf] ?? !automatic, missing = items.reduce((sum, station) => sum + station.waiting, 0);
        return <section key={shelf} className="mb-3" aria-label={shelf}>
        <h2><button type="button" aria-expanded={open} onClick={() => toggle(shelf, !open)} className={`flex min-h-16 w-full items-center gap-4 rounded-2xl bg-surface/60 px-4 text-left hover:bg-hover/60 ${focus}`}>
          <ChevronDown className={`size-5 shrink-0 text-muted transition-transform motion-reduce:transition-none ${open ? "" : "-rotate-90"}`} aria-hidden />
          <span className="min-w-0 flex-1"><span className="block truncate text-lg font-bold">{shelf}</span>
            <span className="block truncate text-xs text-muted">{items.length} {items.length === 1 ? "station" : "stations"}{automatic && " · Updated by Mint"}{missing > 0 && ` · Finding ${missing} songs`}</span></span>
          <span aria-hidden className="hidden -space-x-4 sm:flex">{items.slice(0, 5).map((station) => <MintCover key={station.id} cover={station.cover} className="w-11! shadow" />)}</span>
        </button></h2>
        {open && <ul className="mb-6 mt-3 grid gap-3 xl:grid-cols-2">{items.map((station, index) => <li key={station.id} className="flex items-center gap-3 rounded-2xl border border-line/50 bg-surface/60 p-3">
          <button type="button" onClick={() => setEditing({ id: station.id })} className={`flex min-w-0 flex-1 items-center gap-4 rounded-xl text-left ${focus} ${station.published ? "" : "opacity-60"}`} aria-label={`Edit ${station.title}`}>
            <MintCover cover={station.cover} className="w-20! shrink-0" />
            <span className="min-w-0"><span className="block truncate font-bold">{station.title}</span>
              <span className="mt-0.5 block truncate text-xs text-muted">{stationKind(station)} · {station.kind === "chart" ? "Updates daily" : `${station.matched + station.waiting} songs`}{!station.published && " · Hidden"}</span>
              <span className="mt-1.5 flex flex-wrap gap-x-3 text-xs text-faint"><span className="inline-flex items-center gap-1"><Heart className="size-3" aria-hidden />{station.saves} saved</span>
                {station.waiting > 0 && <span className="text-action">Finding {station.waiting}</span>}{station.missing > 0 && <span className="text-warn">{station.missing} not found</span>}</span></span>
          </button>
          <span className="grid shrink-0 grid-cols-2 sm:flex">
            {station.missing > 0 && <button type="button" className={`${iconButton} sm:size-9!`} title="Look again for missing songs" aria-label={`Look again for missing songs in ${station.title}`} onClick={() => void run(() => call(`/${station.id}/rematch`, "POST", {}), "Looking again")}><RotateCcw className="size-4" aria-hidden /></button>}
            <button type="button" className={`${iconButton} sm:size-9!`} disabled={!index} aria-label={`Move ${station.title} earlier`} onClick={() => reorder(station, -1)}><ChevronUp className="size-4" aria-hidden /></button>
            <button type="button" className={`${iconButton} sm:size-9!`} disabled={index === items.length - 1} aria-label={`Move ${station.title} later`} onClick={() => reorder(station, 1)}><ChevronDown className="size-4" aria-hidden /></button>
            <button type="button" className={`${iconButton} sm:size-9!`} title={station.published ? "Hide" : "Publish"} aria-label={`${station.published ? "Hide" : "Publish"} ${station.title}`} onClick={() => void run(() => call(`/${station.id}/publish`, "POST", { published: !station.published }), station.published ? "Hidden" : "Published")}>{station.published ? <Eye className="size-4" aria-hidden /> : <EyeOff className="size-4" aria-hidden />}</button>
            {station.kind !== "chart" && <button type="button" className={`${iconButton} sm:size-9!`} aria-label={`Delete ${station.title}`} onClick={() => setDeleting(station)}><Trash2 className="size-4" aria-hidden /></button>}
          </span></li>)}</ul>}</section>; })}
      {stations && !stations.length && <p className="rounded-2xl border border-dashed border-line/60 px-6 py-16 text-center text-muted">No stations yet. Make the first one.</p>}
    </>}
    <ConfirmDialog open={!!deleting} onOpenChange={(open) => { if (!open) setDeleting(null); }} title={`Delete ${deleting?.title ?? "station"}?`} confirmLabel="Delete"
      description="It disappears for everyone, including people who saved it. Songs already in the library stay. You can hide it instead."
      onConfirm={() => { const { id } = deleting!; setDeleting(null); void run(() => call(`/${id}`, "DELETE"), "Station deleted"); }} />
  </section>;
}
