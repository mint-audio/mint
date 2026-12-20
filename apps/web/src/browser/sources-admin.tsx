// Admin portal → Plugins → Sources: how Mint chooses when several sources have a song, and how well each of them does.
import { useCallback, useEffect, useState, type KeyboardEvent, type PointerEvent } from "react";
import { ListOrdered, Loader2, Scale, SlidersHorizontal, Waypoints } from "lucide-react";
import { CHOOSING, HIGHEST, LOOKS, shareLabel, sourceCompare, sourceSettings, sourceStats, speedLabel, startLabel, successOf, usualQuality, type AdminSource, type SourceCompare, type SourceSettings, type SourceSettingsChange, type SourceStats, type SourceStatsPage } from "@mint/client/choosing";
import { Switch } from "@/components/ui/interactive";
import { useToast } from "@/components/ui/toast";
import { Panel } from "./acquisition-admin";
import { mintRequest } from "./assistant";
import type { BrowserUser } from "./auth-api";
import Link from "./link";
import { LinkedMusic } from "./links-admin";
import { Offers, Options, says, SourceList, useSaved } from "./song-sources";
import { AdminHeader, focus, panel, primary, secondary } from "./stations-admin/shared";
import { Versions } from "./sources-versions";

const at = "/api/admin/sources";
const many = (count: number, one: string) => `${count.toLocaleString()} ${count === 1 ? one : `${one}s`}`;

export function BrowserSourcesAdmin({ user }: { user: BrowserUser }) {
  if (user.role !== "admin") return <p role="status" className="text-muted">An administrator account is required for this page.</p>;
  return <SourcesAdmin />;
}

function SourcesAdmin() {
  const { data, error, load, change } = useSaved<SourceSettings, SourceSettingsChange>(at, sourceSettings);
  // Somebody who just started a comparison, from a song, finds it at the top.
  const [first] = useState(() => window.location.hash === "#compare");
  const compare = data && data.sources.filter(({ on }) => on).length > 1 && <Compare />;
  return <section className="@container mx-auto max-w-5xl space-y-6 pb-10">
    <AdminHeader icon={Waypoints} title="Sources" description="When several sources have a song, Mint compares what they offer and takes one. Here you decide how, and see how each of them does." />
    {error && <div role="alert" className={panel}><p>{error}</p><button type="button" className={`${secondary} mt-3`} onClick={() => void load()}>Try again</button></div>}
    {!data ? !error && <div aria-label="Loading" className="h-64 animate-pulse rounded-2xl bg-elevated" />
      : !data.sources.length ? <div className={`${panel} grid justify-items-center gap-3 py-14 text-center`}><Waypoints className="size-10 text-muted" aria-hidden /><h2 className="text-xl font-bold">No sources yet</h2>
        <p className="max-w-md text-muted">Songs that aren’t on this server come from plugins. Once there are two or more, Mint compares them.</p><Link href="/app/manage?tab=plugins" className={secondary}>See plugins</Link></div>
      : <>{first && compare}<SourcesSettings settings={data} onChange={(body, shown) => void change(body, shown)} />
        <Versions whenAdded={data.whenAdded} onWhenAdded={(whenAdded) => void change({ whenAdded }, { ...data, whenAdded })} /><LinkedMusic /><Stats one={data.sources.length < 2} />{!first && compare}</>}
  </section>;
}

const place = ({ here, volunteers, managed }: AdminSource) => [
  here && (managed === "launcher" ? "On this server, managed in the launcher" : managed === "settings" ? "On this server, set up in its settings" : "On this server"),
  volunteers > 0 && `${many(volunteers, "volunteer")} ready`, !here && !volunteers && "Only from volunteers, and none is ready",
].filter(Boolean).join(" · ");

export function SourcesSettings({ settings, onChange }: { settings: SourceSettings; onChange: (change: SourceSettingsChange, shown: SourceSettings) => void }) {
  const { mode, membersChoose, lookMs, highest, sources } = settings, one = sources.length < 2;
  const set = (change: Omit<SourceSettingsChange, "order" | "on">) => onChange(change, { ...settings, ...change });
  const looks = LOOKS.some(({ ms }) => ms === lookMs) ? LOOKS : [...LOOKS, { ms: lookMs, label: `${lookMs / 1000} seconds` }].sort((a, b) => a.ms - b.ms);
  return <>
    {!one && <Panel title="How Mint chooses" icon={<SlidersHorizontal className="size-5 text-muted" aria-hidden />}>
      <Options columns label="How Mint chooses" name="choosing" value={mode} options={CHOOSING.map((option) => option.id === "order" ? { ...option, title: "In order", detail: "The first source in the order below that has the song" } : option)} onChange={(mode) => set({ mode })} />
      <div className="mt-4 divide-y divide-line/40 border-t border-line/40">
        <div className="flex items-center justify-between gap-4 py-3"><div><p className="text-sm font-semibold">Members may choose for themselves</p><p className="text-xs text-muted">Each in their own settings. This server’s quality limit counts for everyone.</p></div>
          <Switch label="Members may choose for themselves" checked={membersChoose} onCheckedChange={(membersChoose) => set({ membersChoose })} /></div>
        <label className="flex flex-wrap items-center justify-between gap-x-4 gap-y-2 pt-3"><span><span className="block text-sm font-semibold">Look around for at most</span><span className="block text-xs text-muted">Who answers later isn’t waited for. The answer still counts for the next time.</span></span>
          <select value={lookMs} onChange={(event) => set({ lookMs: Number(event.target.value) })} className={`min-h-11 rounded-xl bg-elevated px-3 text-sm font-semibold ring-1 ring-line/60 ${focus}`}>{looks.map(({ ms, label }) => <option key={ms} value={ms}>{label}</option>)}</select></label>
      </div>
    </Panel>}
    <div className="grid grid-cols-1 items-start gap-6 @3xl:grid-cols-2">
      <Panel title={one ? "Your source" : "Order"} icon={<ListOrdered className="size-5 text-muted" aria-hidden />}>
        <p className="-mt-2 mb-2 text-sm text-muted">{one ? "With a second one, Mint compares them and you can choose how." : `${mode === "order" ? "The first one that has a song is taken. Drag to change it." : "Decides when two are equally good. Drag to change it."} Mint asks every source that is on whether it has a song, by its title and artist.`}</p>
        <SourceList label="Sources" sources={sources} line={place}
          onOrder={one ? undefined : (order) => onChange({ order }, { ...settings, sources: order.map((id) => sources.find((source) => source.id === id)!) })}
          end={({ id, name, on }) => <Switch label={`Take songs from ${name}`} checked={on} onCheckedChange={(now) => onChange({ on: { [id]: now } }, { ...settings, sources: sources.map((source) => source.id === id ? { ...source, on: now } : source) })} />} />
      </Panel>
      <Panel title="Highest quality to keep" icon={<Waypoints className="size-5 text-muted" aria-hidden />}>
        <p className="-mt-2 mb-2 text-sm text-muted">Better files need more space on this server’s disk.</p>
        <Options label="Highest quality to keep" name="highest" value={highest} options={HIGHEST} onChange={(highest) => set({ highest })} />
      </Panel>
    </div>
  </>;
}

const dash = "–";
const cells = (total: SourceStats): [label: string, value: string][] => {
  const success = successOf(total);
  return [["Songs", total.saved.toLocaleString()], ["Worked", success === null ? dash : shareLabel(success)], ["Answers in", total.startMs === null ? dash : startLabel(total.startMs)],
    ["Speed", total.speed === null ? dash : speedLabel(total.speed)], ["Usual quality", usualQuality(total) ?? dash]];
};
const columns = "@2xl:grid @2xl:grid-cols-[minmax(0,1fr)_4rem_5rem_6rem_6rem_8rem] @2xl:items-baseline @2xl:gap-4";

/** What else is worth knowing, in words. */
const notes = ({ asked, had, silent, overstated, songs }: SourceStats) => [
  asked > 0 && `had ${had.toLocaleString()} of ${asked.toLocaleString()} songs it was asked for`, silent > 0 && `gave no answer ${silent.toLocaleString()} ${silent === 1 ? "time" : "times"}`,
  !!overstated && `${shareLabel(overstated)} were worse than announced`, songs > 0 && `${many(songs, "song")} in Mint now`].filter((text) => typeof text === "string").join(", ");
const upper = (text: string) => text && text[0]!.toUpperCase() + text.slice(1);

function Line({ name, note, total, inner = false }: { name: string; note?: string; total: SourceStats; inner?: boolean }) {
  return <div className={`${columns} ${inner ? "py-2 text-muted" : "py-3"}`}>
    <div className="min-w-0"><p className={inner ? "truncate text-sm @2xl:pl-4" : "truncate font-semibold"}>{name}</p>{note && <p className="text-xs leading-relaxed text-muted">{note}</p>}</div>
    <dl className="mt-2 grid grid-cols-2 gap-x-4 gap-y-1 text-sm tabular-nums @2xl:contents">{cells(total).map(([label, value]) =>
      <div key={label} className="flex justify-between gap-2 last:col-span-2 @2xl:block @2xl:text-right @2xl:last:col-span-1"><dt className="text-muted @2xl:sr-only">{label}</dt><dd>{value}</dd></div>)}</dl>
  </div>;
}

const MEASURES = [
  { id: "songs", label: "Songs", about: "Songs a day", text: (value: number) => many(value, "song") },
  { id: "start", label: "Answer time", about: "Time until a song begins to arrive", text: startLabel },
  { id: "speed", label: "Speed", about: "How fast songs arrive", text: speedLabel },
] as const;
type Measure = (typeof MEASURES)[number];
type Day = SourceStatsPage["sources"][number]["daily"][number];
const value = (day: Day | undefined, { id }: Measure) => !day ? null : id === "songs" ? day.saved : id === "start" ? day.startMs : day.speed;
const dayName = (day: string) => new Date(`${day}T12:00:00`).toLocaleDateString(undefined, { month: "short", day: "numeric" });
/** Every day up to today, or to the server's if it is already ahead. */
export function daysUntil(today: string, count: number, known: readonly string[] = []): string[] {
  const last = Date.parse([today, ...known].sort().at(-1)!);
  return Array.from({ length: count }, (_, index) => new Date(last - (count - 1 - index) * 86_400_000).toISOString().slice(0, 10));
}

/** One source's days as bars. All sources share one scale, so they can be compared. */
function Days({ name, days, daily, measure, most }: { name: string; days: string[]; daily: readonly Day[]; measure: Measure; most: number }) {
  const [on, setOn] = useState<number | null>(null);
  const byDay = new Map(daily.map((day) => [day.day, day])), values = days.map((day) => value(byDay.get(day), measure));
  const told = (index: number) => {
    const day = byDay.get(days[index]!), failed = day && measure.id === "songs" ? day.tried - day.saved : 0;
    return `${index === days.length - 1 ? "Today" : dayName(days[index]!)}: ${values[index] === null ? "nothing" : measure.text(values[index]!)}${failed > 0 ? `, ${failed} failed` : ""}`;
  };
  const point = (event: PointerEvent<HTMLElement>) => {
    const box = event.currentTarget.getBoundingClientRect();
    setOn(Math.max(0, Math.min(days.length - 1, Math.floor((event.clientX - box.left) / box.width * days.length))));
  };
  const step = (event: KeyboardEvent) => {
    const by = event.key === "ArrowLeft" ? -1 : event.key === "ArrowRight" ? 1 : 0;
    if (by) { event.preventDefault(); setOn((old) => Math.max(0, Math.min(days.length - 1, (old ?? days.length - 1) + by))); }
  };
  return <figure className="min-w-0">
    <figcaption className="flex items-baseline justify-between gap-3 text-sm"><span className="truncate font-semibold">{name}</span><span aria-live="polite" className="shrink-0 tabular-nums text-muted">{told(on ?? days.length - 1)}</span></figcaption>
    <div role="img" tabIndex={0} aria-label={`${name}, ${measure.about.toLowerCase()}. Press the left and right arrows for single days.`} onPointerMove={point} onPointerDown={point} onPointerLeave={() => setOn(null)} onBlur={() => setOn(null)} onKeyDown={step}
      className={`mt-2 flex h-20 touch-pan-y items-end border-b border-line/60 ${focus}`}>{values.map((value, index) =>
        <span key={days[index]} className={`flex h-full flex-1 items-end ${days.length > 45 ? "px-px sm:px-[1.5px]" : "px-px"}`}><span className="mx-auto block w-full max-w-6 rounded-t-[4px] bg-action transition-opacity" style={{ height: value ? `${Math.max(4, value / most * 100)}%` : 0, opacity: on === null || on === index ? 1 : .4 }} /></span>)}</div>
    <div aria-hidden className="mt-1 flex justify-between text-[11px] text-muted"><span>{dayName(days[0]!)}</span><span>Today</span></div>
  </figure>;
}

export function StatsView({ page, measure, today }: { page: SourceStatsPage; measure: Measure; today: string }) {
  const days = daysUntil(today, page.days, page.sources.flatMap(({ daily }) => daily.map(({ day }) => day)));
  const most = Math.max(1, ...page.sources.flatMap(({ daily }) => daily.map((day) => value(day, measure) ?? 0)));
  const busy = days.filter((day) => page.sources.some(({ daily }) => daily.some((entry) => entry.day === day)));
  return <>
    <div className="@container divide-y divide-line/40">
      <div aria-hidden className={`hidden pb-2 text-xs font-semibold text-muted ${columns}`}><span>Source</span>{["Songs", "Worked", "Answers in", "Speed", "Usual quality"].map((label) => <span key={label} className="text-right">{label}</span>)}</div>
      {page.sources.map(({ id, name, total, computers }) => <div key={id}><Line name={name} note={upper(notes(total)) || "Not used in these days"} total={total} />
        {(computers.length > 1 || computers[0]?.worker) && <details className="pb-3 text-sm"><summary className={`inline-flex min-h-11 w-fit cursor-pointer items-center rounded text-muted ${focus}`}>By computer</summary>
          {computers.map((computer) => <Line key={computer.worker?.id ?? ""} inner name={computer.worker?.name ?? "This server"} total={computer.total} />)}</details>}</div>)}
    </div>
    <h3 className="mt-6 font-bold">{measure.about}</h3>
    <div className="mt-3 grid grid-cols-1 gap-x-8 gap-y-6 sm:grid-cols-2">{page.sources.map(({ id, name, daily }) => <Days key={id} name={name} days={days} daily={daily} measure={measure} most={most} />)}</div>
    {busy.length > 0 && <details className="mt-4 text-sm text-muted"><summary className={`inline-flex min-h-11 w-fit cursor-pointer items-center rounded ${focus}`}>Show the numbers</summary>
      <div className="mt-2 max-h-80 overflow-auto"><table className="w-full tabular-nums"><thead><tr><th className="py-1 text-left font-semibold">Day</th>{page.sources.map(({ id, name }) => <th key={id} className="py-1 pl-4 text-right font-semibold">{name}</th>)}</tr></thead>
        <tbody>{busy.toReversed().map((day) => <tr key={day}><th scope="row" className="whitespace-nowrap py-1 text-left font-normal">{dayName(day)}</th>{page.sources.map(({ id, daily }) => {
          const shown = value(daily.find((entry) => entry.day === day), measure);
          return <td key={id} className="py-1 pl-4 text-right">{shown === null ? dash : measure.text(shown)}</td>;
        })}</tr>)}</tbody></table></div></details>}
  </>;
}

const pill = (on: boolean) => `min-h-11 flex-1 whitespace-nowrap rounded-full px-3 text-sm sm:px-4 font-semibold ${focus} ${on ? "bg-elevated text-fg shadow" : "text-muted hover:text-fg"}`;
const bar = "flex w-full rounded-full bg-bg/60 p-1 ring-1 ring-line/50 sm:inline-flex sm:w-auto";

function Stats({ one }: { one: boolean }) {
  const [days, setDays] = useState(30), [measure, setMeasure] = useState<Measure>(MEASURES[0]);
  const [page, setPage] = useState<SourceStatsPage | null>(null), [error, setError] = useState(""), [again, setAgain] = useState(0);
  useEffect(() => {
    let active = true;
    void mintRequest(`${at}/stats?days=${days}`).then((body) => {
      const next = sourceStats(body);
      if (active) { setPage(next ?? page); setError(next ? "" : "The numbers couldn’t be read. Try again."); }
    }, (failure: unknown) => { if (active) setError(says(failure)); });
    return () => { active = false; };
  // The page before stays until the next one is there.
  }, [days, again]);
  return <section className={panel} aria-labelledby="source-stats">
    <div className="flex flex-wrap items-center justify-between gap-3"><h2 id="source-stats" className="text-lg font-bold">{one ? "How it does" : "How they do"}</h2>
      <div className="flex w-full flex-wrap gap-2 sm:w-auto"><div role="group" aria-label="How far back" className={bar}>{[7, 30, 90].map((count) => <button key={count} type="button" aria-pressed={days === count} className={pill(days === count)} onClick={() => setDays(count)}>{count} days</button>)}</div>
        <div role="group" aria-label="What the bars show" className={bar}>{MEASURES.map((option) => <button key={option.id} type="button" aria-pressed={measure === option} className={pill(measure === option)} onClick={() => setMeasure(option)}>{option.label}</button>)}</div></div></div>
    {error && <p role="alert" className="mt-4 flex flex-wrap items-center gap-3 text-sm text-danger">{error}<button type="button" className={secondary} onClick={() => setAgain((old) => old + 1)}>Try again</button></p>}
    {page ? page.sources.some(({ total }) => total.asked || total.tried || total.songs) ? <div className={`mt-4 transition-opacity ${page.days === days ? "" : "opacity-50"}`}><StatsView page={page} measure={measure} today={new Date().toLocaleDateString("sv")} /></div>
      : <p className="mt-4 text-sm text-muted">Nothing counted yet. This fills up as songs come in.</p>
      : !error && <div aria-label="Loading" className="mt-4 h-40 animate-pulse rounded-xl bg-elevated" />}
  </section>;
}

export function CompareView({ result }: { result: SourceCompare }) {
  return <ul className="mt-4 grid grid-cols-1 gap-4 lg:grid-cols-2">{result.songs.map((song) => <li key={song.trackId} className="min-w-0 rounded-xl bg-bg/40 p-4">
    <p className="truncate font-bold">{song.title}</p><p className="truncate text-sm text-muted">{song.artist}</p>
    {song.offers.length > 0 && <div className="mt-2"><Offers offers={song.offers.map((offer) => ({ ...offer, more: offer.speed === null ? null : speedLabel(offer.speed) }))} /></div>}
    {song.reason && <p className="mt-2 text-sm text-muted">{song.reason}</p>}
  </li>)}</ul>;
}

/** Tries a few songs on every source. It reads only the beginning of each and keeps nothing. */
function Compare() {
  const { showToast } = useToast();
  const [result, setResult] = useState<SourceCompare | null>(null), [busy, setBusy] = useState(false);
  const take = useCallback((body: unknown) => { const next = sourceCompare(body); if (next) setResult(next); return next; }, []);
  const look = useCallback(() => mintRequest(`${at}/compare`).then(take, () => null), [take]);
  const running = result?.state === "running";
  useEffect(() => { void look(); }, [look]);
  useEffect(() => {
    if (!running) return;
    const timer = window.setInterval(() => void look(), 1500);
    return () => window.clearInterval(timer);
  }, [running, look]);
  const run = async (method: "POST" | "DELETE") => {
    setBusy(true);
    try { if (!take(await mintRequest(`${at}/compare`, method, method === "POST" ? {} : undefined))) await look(); } catch (failure) { showToast(says(failure), "error"); } finally { setBusy(false); }
  };
  return <section className={panel} aria-labelledby="compare-sources">
    <div className="flex flex-wrap items-center justify-between gap-3"><div><h2 id="compare-sources" className="text-lg font-bold">Compare sources</h2><p className="max-w-prose text-sm text-muted">Asks every source for a few songs that came in lately. Only the beginning of each is loaded, and nothing is kept.</p></div>
      {running ? <button type="button" className={secondary} disabled={busy} onClick={() => void run("DELETE")}>Stop</button>
        : <button type="button" className={primary} disabled={busy} onClick={() => void run("POST")}>{busy ? <Loader2 className="size-4 animate-spin" aria-hidden /> : <Scale className="size-4" aria-hidden />}{result?.songs.length ? "Compare again" : "Compare sources"}</button>}</div>
    {running && <div className="mt-4"><p role="status" className="text-sm text-muted">Trying song {Math.min(result.done + 1, result.total)} of {result.total}…</p>
      <div className="mt-2 h-1.5 overflow-hidden rounded-full bg-elevated"><div className="h-full rounded-full bg-action transition-[width] duration-500" style={{ width: `${result.total ? Math.max(3, result.done / result.total * 100) : 3}%` }} /></div></div>}
    {result?.state === "stopped" && <p role="status" className="mt-4 text-sm text-muted">Stopped after {many(result.done, "song")}.</p>}
    {result && result.songs.length > 0 && <CompareView result={result} />}
    {result?.state === "done" && !result.songs.length && <p role="status" className="mt-4 text-sm text-muted">There was no song to try yet.</p>}
  </section>;
}
