import { pictureUrl } from "@mint/client/picture";
import { useEffect, useMemo, useState } from "react";
import { ArrowLeft, ChevronDown, ChevronUp, ClipboardPaste, ListMusic, Loader2, Plus, Save, Search, X } from "lucide-react";
import { coverFrom, stationKind } from "@mint/client/stations";
import { Switch } from "@/components/ui/interactive";
import { useToast } from "@/components/ui/toast";
import { safeThumbnailUrl, searchCatalog, type CatalogRow } from "../catalog-api";
import { CoverDesigner } from "./cover-designer";
import { asError, call, Field, field, focus, ghost, iconButton, panel, primary, Problems, secondary, StationError, type Draft, type DraftTrack } from "./shared";

const same = (a: DraftTrack, b: DraftTrack) => `${a.title}\n${a.artist}`.toLowerCase() === `${b.title}\n${b.artist}`.toLowerCase();
export const blank = (): Draft => ({ id: "", kind: "station", title: "", subtitle: "", description: "", category: "Mint stations", published: true, tracks: [],
  cover: coverFrom(Math.floor(Math.random() * 160), "New\nstation", "Station") });

export function StationBuilder({ id, categories, onClose, onSaved }: { id: string | null; categories: string[]; onClose: () => void; onSaved: () => void }) {
  const [draft, setDraft] = useState<Draft | null>(id ? null : blank);
  const [error, setError] = useState<StationError | null>(null);
  const [busy, setBusy] = useState(false);
  const [dirty, setDirty] = useState(false);
  // Cover text follows the name until someone edits it.
  const [linked, setLinked] = useState(!id);
  const { showToast } = useToast();
  useEffect(() => { if (id) call<Draft>(`/${id}`).then(setDraft, (failure: unknown) => setError(asError(failure))); }, [id]);
  useEffect(() => {
    if (!dirty) return;
    const warn = (event: BeforeUnloadEvent) => event.preventDefault();
    window.addEventListener("beforeunload", warn);
    return () => window.removeEventListener("beforeunload", warn);
  }, [dirty]);
  const photos = useMemo(() => [...new Set((draft?.tracks ?? []).flatMap((track) => safeThumbnailUrl(track.artworkUrl) ?? []))].slice(0, 24), [draft?.tracks]);
  if (!draft) return <section className="mx-auto max-w-6xl">{error ? <><Problems error={error} /><button type="button" className={`${secondary} mt-4`} onClick={onClose}>Back to stations</button></>
    : <div aria-busy aria-label="Loading station" className="h-96 animate-pulse rounded-2xl bg-surface/70" />}</section>;

  const set = (part: Partial<Draft>) => { setDirty(true); setDraft({ ...draft, ...part }); };
  const rename = (title: string) => set({ title, ...(linked ? { cover: { ...draft.cover, title: title.slice(0, 40).trim().replace(/ /, "\n") } } : {}) });
  const chart = draft.kind === "chart";
  const save = async () => {
    setBusy(true); setError(null);
    const { kind, title, subtitle, description, category, cover, published, tracks } = draft;
    const body = { kind, title, subtitle, description, category, cover, published, ...(id ? { id } : {}), ...(chart ? {} : { tracks: tracks.map(({ title: name, artist }) => ({ title: name, artist })) }) };
    try {
      await (id ? call(`/${id}`, "PUT", body) : call("", "POST", body));
      setDirty(false); showToast(`${title} saved`, "success"); onSaved();
    } catch (failure) { setError(asError(failure)); window.scrollTo({ top: 0, behavior: "smooth" }); }
    finally { setBusy(false); }
  };
  const leave = () => { if (!dirty || window.confirm("Leave without saving this station?")) onClose(); };

  return <section className="mx-auto max-w-6xl pb-16">
    <header className="sticky top-0 z-10 mb-6 flex flex-wrap items-center gap-3 rounded-2xl bg-elevated/90 p-3 backdrop-blur">
      <button type="button" className={iconButton} aria-label="Back to stations" onClick={leave}><ArrowLeft className="size-5" aria-hidden /></button>
      <h1 className="min-w-0 flex-1 truncate text-2xl font-extrabold tracking-tight">{id ? draft.title || "Untitled" : "New station"}</h1>
      <Switch showLabel checked={draft.published} onCheckedChange={(published) => set({ published })} label="Published" />
      <button type="button" className={primary} disabled={busy || !draft.title.trim() || (!chart && !draft.tracks.length)} onClick={() => void save()}>
        {busy ? <Loader2 className="size-4 animate-spin" aria-hidden /> : <Save className="size-4" aria-hidden />}Save</button>
    </header>
    {error && <div className="mb-6"><Problems error={error} /></div>}
    <div className="grid items-start gap-6 lg:grid-cols-[minmax(0,1fr)_21rem]">
      <div className="min-w-0 space-y-6">
        <div className={`${panel} grid gap-4 sm:grid-cols-2`}>
          <div className="sm:col-span-2"><Field label="Name"><input autoFocus={!id} maxLength={80} className={`${field} text-lg font-bold`} value={draft.title} onChange={(event) => rename(event.target.value)} placeholder="Midnight Drive" /></Field></div>
          <Field label="Subtitle"><input maxLength={120} className={field} value={draft.subtitle} onChange={(event) => set({ subtitle: event.target.value })} placeholder="Synths after midnight" /></Field>
          <Field label="Shelf" hint="Groups stations together"><input maxLength={60} list="station-shelves" className={field} value={draft.category} onChange={(event) => set({ category: event.target.value })} />
            <datalist id="station-shelves">{categories.map((item) => <option key={item} value={item} />)}</datalist></Field>
          <div className="sm:col-span-2"><Field label="Description" hint={`${draft.description.length}/500`}><textarea rows={3} maxLength={500} className={field} value={draft.description} onChange={(event) => set({ description: event.target.value })} /></Field></div>
          {!chart && <div role="group" aria-label="Type" className="inline-flex w-fit rounded-full bg-bg/60 p-1 ring-1 ring-line/50">{(["station", "mixtape"] as const).map((kind) =>
            <button key={kind} type="button" aria-pressed={draft.kind === kind} onClick={() => set({ kind })} className={`min-h-11 rounded-full px-4 text-sm font-semibold ${focus} ${draft.kind === kind ? "bg-elevated text-fg" : "text-muted"}`}>{stationKind({ kind })}</button>)}</div>}
        </div>
        {chart ? <div className={panel}><h2 className="text-lg font-bold">Songs</h2><p className="mt-2 text-sm text-muted">This chart updates itself every day, so its songs can’t be edited. You can change its name, description, shelf and cover.</p></div>
          : <>{draft.automatic && <p className={`${panel} text-sm text-muted`}>Mint picks these songs and refreshes them every week. Change the song list and the station becomes yours: it stops updating.</p>}
          <Tracks tracks={draft.tracks} onChange={(tracks) => set({ tracks })} /></>}
      </div>
      <aside aria-label="Cover" className={`${panel} lg:sticky lg:top-20`}><CoverDesigner cover={draft.cover} photos={photos} onChange={(cover) => { if (cover.title !== draft.cover.title) setLinked(false); set({ cover }); }} /></aside>
    </div>
  </section>;
}

function Tracks({ tracks, onChange }: { tracks: DraftTrack[]; onChange: (tracks: DraftTrack[]) => void }) {
  const [query, setQuery] = useState("");
  const [results, setResults] = useState<CatalogRow[]>([]);
  const [status, setStatus] = useState("");
  const [paste, setPaste] = useState<string | null>(null);
  useEffect(() => {
    const controller = new AbortController();
    const timer = window.setTimeout(() => {
      if (!query.trim()) { setResults([]); setStatus(""); return; }
      setStatus("Searching…");
      searchCatalog(query, "ytmusic", "song", "us", controller.signal).then((page) => { setResults(page.results.slice(0, 6)); setStatus(page.results.length ? "" : "No songs found."); },
        (failure: unknown) => { if (!controller.signal.aborted) setStatus(asError(failure).message); });
    }, 350);
    return () => { window.clearTimeout(timer); controller.abort(); };
  }, [query]);
  const add = (items: DraftTrack[]) => onChange(items.reduce((list, item) => list.some((track) => same(track, item)) || list.length >= 200 ? list : [...list, item], tracks));
  const move = (from: number, to: number) => { const next = [...tracks]; const [item] = next.splice(from, 1); next.splice(to, 0, item!); onChange(next); };
  // "Song – Artist", one per line.
  const pasted = (paste ?? "").split("\n").flatMap((line): DraftTrack[] => {
    const [title, ...artist] = line.replace(/^\s*\d+[.)]\s+/, "").split(/\s+[-–—]\s+/);
    return title?.trim() && artist.length ? [{ title: title.trim(), artist: artist.join(" - ").trim() }] : [];
  });
  return <div className={panel}>
    <div className="flex flex-wrap items-center justify-between gap-2"><h2 className="text-lg font-bold">Songs <span className="font-normal text-muted">{tracks.length}/200</span></h2>
      <button type="button" className={ghost} aria-expanded={paste !== null} onClick={() => setPaste(paste === null ? "" : null)}><ClipboardPaste className="size-4" aria-hidden />Paste a list</button></div>
    {paste !== null && <div className="mt-3"><textarea autoFocus rows={6} className={`${field} font-mono text-sm`} value={paste} onChange={(event) => setPaste(event.target.value)} aria-label="Song list" placeholder={"Nightcall - Kavinsky\nMidnight City - M83"} />
      <button type="button" className={`${secondary} mt-3`} disabled={!pasted.length} onClick={() => { add(pasted); setPaste(null); }}>Add {pasted.length} {pasted.length === 1 ? "song" : "songs"}</button></div>}
    <div className="relative mt-4"><Search className="pointer-events-none absolute left-4 top-1/2 size-4 -translate-y-1/2 text-muted" aria-hidden />
      <input type="search" maxLength={200} className={`${field} pl-11`} value={query} onChange={(event) => setQuery(event.target.value)} placeholder="Search for songs to add" aria-label="Search for songs to add" /></div>
    {status && <p role="status" className="mt-3 text-sm text-muted">{status}</p>}
    {!!results.length && query.trim() && <ul className="mt-3 rounded-xl bg-bg/50 p-2" aria-label="Search results">{results.map((row) => {
      const track: DraftTrack = { title: row.title, artist: row.artist, artworkUrl: row.thumbnail_url };
      const added = tracks.some((item) => same(item, track));
      return <li key={row.key} className="flex items-center gap-3 rounded-lg p-2 hover:bg-hover"><Thumb track={track} /><Name track={track} />
        <button type="button" className={iconButton} disabled={added} aria-label={added ? `${row.title} is in this station` : `Add ${row.title}`} onClick={() => add([track])}><Plus className="size-5" aria-hidden /></button></li>;
    })}</ul>}
    {tracks.length ? <ol className="mt-4 divide-y divide-line/30">{tracks.map((track, index) => <li key={`${track.title}\n${track.artist}`} className="flex items-center gap-3 py-2">
      <span className="w-6 shrink-0 text-right text-xs tabular-nums text-faint">{index + 1}</span><Thumb track={track} /><Name track={track} />
      {track.state === "missing" ? <span className="rounded-full bg-warn/15 px-2 py-1 text-xs font-semibold text-warn">Not found</span>
        : track.state === "pending" ? <span className="text-xs text-muted">Finding…</span> : null}
      <span className="flex shrink-0">
        <button type="button" className={`${iconButton} sm:size-9!`} disabled={!index} aria-label={`Move ${track.title} up`} onClick={() => move(index, index - 1)}><ChevronUp className="size-4" aria-hidden /></button>
        <button type="button" className={`${iconButton} sm:size-9!`} disabled={index === tracks.length - 1} aria-label={`Move ${track.title} down`} onClick={() => move(index, index + 1)}><ChevronDown className="size-4" aria-hidden /></button>
        <button type="button" className={`${iconButton} sm:size-9!`} aria-label={`Remove ${track.title}`} onClick={() => onChange(tracks.filter((_, at) => at !== index))}><X className="size-4" aria-hidden /></button></span>
    </li>)}</ol> : <p className="mt-6 rounded-xl border border-dashed border-line/60 px-6 py-10 text-center text-sm text-muted">Search above, or paste a list of songs.</p>}
  </div>;
}

function Thumb({ track }: { track: DraftTrack }) {
  const src = safeThumbnailUrl(track.artworkUrl);
  return <span className="grid size-10 shrink-0 place-items-center overflow-hidden rounded-md bg-elevated text-faint">{src ? <img src={pictureUrl(src)} alt="" loading="lazy" referrerPolicy="no-referrer" className="size-full object-cover" /> : <ListMusic className="size-4" aria-hidden />}</span>;
}
const Name = ({ track }: { track: DraftTrack }) => <span className="min-w-0 flex-1"><span className="block truncate text-sm font-semibold">{track.title}</span><span className="block truncate text-xs text-muted">{track.artist}</span></span>;
