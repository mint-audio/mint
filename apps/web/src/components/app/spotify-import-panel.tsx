"use client";

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Disc3, FileUp, Heart, ListMusic, Loader2, Music2, Search, ShieldCheck } from "lucide-react";
import { pastedImport, readMusicFiles, type FileImport, type SpotifyImportDetail, type SpotifyImportProvider, type SpotifyImportSummary } from "@mint/client";
import { Badge, Button } from "@/components/ui/primitives";
import { AddSongs } from "@/browser/playlist-detail";
import { Dialog } from "@/components/ui/interactive";
import { spotifyImportClient as api } from "@/lib/spotify-import-client";
import {
  FAILED_PAGE_SIZE, failedListNote, importHeadline, importProgress, importTone, isImportActive, nextFailedLimit, providerName, sourceKindLabel,
} from "@/lib/spotify-import-model";

const POLL_MS = 5_000;
const focus = "focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-action";
const message = (reason: unknown, fallback: string) => reason instanceof Error ? reason.message : fallback;
type Source = SpotifyImportDetail["sources"][number];
type Run = (action: () => Promise<unknown>) => Promise<void>;
type SignIn = "spotify";
/** `lists`: links, pasted songs and files, which need no sign-in. */
export type ImportProviders = Record<SignIn, boolean> & { lists?: boolean };
const PROVIDERS: SignIn[] = ["spotify"];

const HERO: Record<SignIn | "none" | "lists", { title: string; text: string; privacy?: string }> = {
  lists: { title: "Bring your music", text: "Paste a link to a public playlist, paste a list of songs, or add files another app exported. Spotify’s history files bring your old plays too. Mint finds each song for you." },
  spotify: { title: "Import from Spotify", text: "Bring over your liked songs, playlists and saved albums. Mint finds and downloads each song for you.", privacy: "You sign in with Spotify every time. Mint never stays connected or keeps your Spotify login." },
  none: { title: "Import your music", text: "Bring your liked songs and playlists over from another service. Mint finds and downloads each song for you." },
};

function usePolling(active: boolean, reload: () => void) {
  useEffect(() => {
    if (!active) return;
    const timer = setInterval(reload, POLL_MS);
    // An import brought playlists the sidebar hasn't seen.
    return () => { clearInterval(timer); window.dispatchEvent(new Event("mint:music-changed")); };
  }, [active, reload]);
}

/** One-time import from another service: sign in, choose what to bring over in a modal, then follow progress and fix anything that could not be imported. */
export function SpotifyImportPanel({ providers, initialImportId, initialError }: { providers: ImportProviders; initialImportId: string | null; initialError: string | null }) {
  const [openId, setOpenId] = useState(initialImportId);
  const [error, setError] = useState(initialError);
  const [busy, setBusy] = useState(false);
  const available = PROVIDERS.filter((provider) => providers[provider]);
  const hero = HERO[providers.lists ? "lists" : available[0] ?? "none"];
  const run: Run = useCallback(async (action) => {
    setBusy(true); setError(null);
    try { await action(); } catch (reason) { setError(message(reason, "That didn't work. Try again.")); }
    finally { setBusy(false); }
  }, []);

  return (
    <div className="space-y-5">
      <div className="relative overflow-hidden rounded-3xl border border-line/50 p-6 sm:p-7"
        style={{ background: "radial-gradient(120% 140% at 0% 0%, color-mix(in oklab, var(--color-action) 20%, transparent), transparent 55%), radial-gradient(90% 120% at 100% 0%, color-mix(in oklab, var(--color-action) 10%, transparent), transparent 60%), var(--color-surface)" }}>
        <div className="flex items-start gap-4">
          <span className="grid size-12 shrink-0 place-items-center rounded-2xl bg-action text-action-ink shadow-lg"><Music2 className="size-6" aria-hidden /></span>
          <div className="min-w-0">
            <h3 className="text-2xl font-extrabold tracking-tight">{hero.title}</h3>
            <p className="mt-1.5 max-w-prose text-sm text-muted">{hero.text}</p>
            {hero.privacy && <p className="mt-3 inline-flex items-center gap-1.5 text-xs text-muted"><ShieldCheck className="size-3.5" aria-hidden />{hero.privacy}</p>}
          </div>
        </div>
      </div>
      {error && <p role="alert" className="rounded-xl bg-danger/10 px-4 py-3 text-sm text-danger">{error}</p>}
      {openId
        ? <ImportDetail id={openId} onBack={() => setOpenId(null)} run={run} busy={busy} />
        : <ImportOverview available={available} lists={!!providers.lists} onOpen={setOpenId} run={run} busy={busy} />}
    </div>
  );
}

/** Links, pasted songs and files: everything goes in one box and starts right away. */
function BringMusic({ onOpen, run, busy }: { onOpen: (id: string) => void; run: Run; busy: boolean }) {
  const [text, setText] = useState("");
  const files = useRef<HTMLInputElement>(null);
  const bring = (what: { link: string } | FileImport) => {
    if ("playlists" in what && !what.playlists.length && !what.history) throw new Error("No songs were found. Put one on each line, like Artist - Title.");
    return api.bring(what).then((started) => onOpen(started.id));
  };
  return <form className="space-y-3" onSubmit={(event) => { event.preventDefault(); void run(async () => bring(pastedImport(text))); }}>
    <label className="block">
      <span className="text-sm font-semibold">Playlist link or songs</span>
      <textarea value={text} onChange={(event) => setText(event.target.value)} rows={5} autoComplete="off" spellCheck={false}
        placeholder={"https://open.spotify.com/playlist/…\n\nor one song on each line:\nArtist - Title"}
        className={`mt-2 block w-full rounded-2xl bg-elevated px-4 py-3 text-base ring-1 ring-line/60 placeholder:text-faint ${focus}`} />
    </label>
    <div className="flex flex-wrap gap-3">
      <Button type="submit" disabled={busy || !text.trim()} loading={busy}>Bring it over</Button>
      <Button type="button" variant="secondary" disabled={busy} onClick={() => files.current?.click()}><FileUp className="size-4" aria-hidden />Choose files</Button>
      <input ref={files} type="file" multiple hidden accept=".csv,.tsv,.txt,.json,.m3u,.m3u8,.zip" aria-label="Exported files" onChange={(event) => {
        const chosen = [...event.target.files ?? []];
        event.target.value = "";
        if (chosen.length) void run(async () => bring(await readMusicFiles(chosen.map((file) =>
          ({ name: file.name, bytes: async () => new Uint8Array(await file.arrayBuffer()) })))));
      }} />
    </div>
  </form>;
}

function ImportOverview({ available, lists, onOpen, run, busy }: { available: SignIn[]; lists: boolean; onOpen: (id: string) => void; run: Run; busy: boolean }) {
  const [past, setPast] = useState<SpotifyImportSummary[] | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const reload = useCallback(() => {
    api.overview().then((overview) => { setPast(overview.imports); setLoadError(null); }, (reason) => setLoadError(message(reason, "Couldn't load imports.")));
  }, []);
  useEffect(reload, [reload]);
  usePolling(!!past?.some((item) => isImportActive(item.status)), reload);

  return (
    <div className="space-y-5">
      {lists && <BringMusic onOpen={onOpen} run={run} busy={busy} />}
      {available.length ? (
        <div className="flex flex-wrap items-center gap-3">
          {lists && <p className="w-full text-sm text-muted">Or bring your whole library at once:</p>}
          {available.map((provider) => (
            <Button key={provider} variant={provider === available[0] && !lists ? "primary" : "secondary"} disabled={busy} loading={busy}
              onClick={() => void run(async () => { const { url } = await api.start(); window.location.assign(url); })}>
              {available.length === 1 ? `Sign in with ${providerName(provider)} to import` : `Import from ${providerName(provider)}`}
            </Button>
          ))}
        </div>
      ) : !lists && (
        <p className="max-w-prose rounded-xl bg-elevated px-4 py-3 text-sm text-muted">Signing in to another service isn’t set up here yet. Ask your administrator.</p>
      )}
      <section aria-labelledby="spotify-past" className="rounded-2xl border border-line/50 bg-bg/50 p-5">
        <h4 id="spotify-past" className="font-semibold">Past imports</h4>
        {loadError ? <p role="alert" className="mt-2 text-sm text-danger">{loadError}</p>
          : past === null ? <p role="status" className="mt-2 text-sm text-muted">Loading…</p>
            : !past.length ? <p className="mt-2 text-sm text-muted">No imports yet.</p>
              : <ul className="mt-2 divide-y divide-line/60">
                {past.map((item) => (
                  <li key={item.id} className="flex flex-wrap items-center justify-between gap-3 py-3">
                    <div className="min-w-0">
                      <p className="font-semibold">{new Date(item.createdAt).toLocaleDateString()} · {providerName(item.provider)}</p>
                      <p aria-live="polite" className="text-sm text-muted">{importHeadline(item)}</p>
                    </div>
                    <Button variant="secondary" onClick={() => onOpen(item.id)}>View</Button>
                  </li>
                ))}
              </ul>}
      </section>
    </div>
  );
}

function ImportDetail({ id, onBack, run, busy }: { id: string; onBack: () => void; run: Run; busy: boolean }) {
  const [data, setData] = useState<SpotifyImportDetail | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [failedLimit, setFailedLimit] = useState(FAILED_PAGE_SIZE);
  const [choosing, setChoosing] = useState(true);
  const reload = useCallback(() => {
    api.detail(id, failedLimit).then((detail) => { setData(detail); setLoadError(null); }, (reason) => setLoadError(message(reason, "Couldn't load this import.")));
  }, [id, failedLimit]);
  useEffect(reload, [reload]);
  usePolling(!!data && isImportActive(data.status), reload);

  if (!data) {
    return <div><Button variant="quiet" onClick={onBack}>All imports</Button>
      {loadError ? <p role="alert" className="mt-2 text-sm text-danger">{loadError}</p> : <p role="status" className="mt-2 text-sm text-muted">Loading…</p>}</div>;
  }
  const scanning = data.status === "scanning" || data.status === "authorizing";
  const note = failedListNote(data.failed.length, data.counts.failed), more = nextFailedLimit(data.failed.length, data.counts.failed);
  const chosen = data.sources.filter((source) => source.selected);

  return (
    <div className="space-y-5">
      <Button variant="quiet" onClick={onBack}>All imports</Button>
      {scanning && <ScanningDialog provider={data.provider} onClose={onBack} />}
      {!scanning && <section aria-labelledby="spotify-import-progress" className="space-y-3 rounded-2xl border border-line/50 bg-bg/50 p-5">
        <div className="flex flex-wrap items-center gap-2">
          <h4 id="spotify-import-progress" className="font-semibold">{data.status === "ready" ? "Choose what to import" : "Import progress"}</h4>
          <Badge tone={importTone(data.status)}>{data.status}</Badge>
        </div>
        <p aria-live="polite" className="text-sm text-muted">{importHeadline(data)}</p>
        {data.error && <p role={data.status === "failed" ? "alert" : "status"} className={`text-sm ${data.status === "failed" ? "text-danger" : "text-muted"}`}>{data.error}</p>}
        {data.status === "ready" && (
          <div className="flex flex-wrap gap-2">
            <Button onClick={() => setChoosing(true)}>{chosen.length ? "Review selection" : "Choose what to import"}</Button>
            <Button variant="quiet" disabled={busy} onClick={() => void run(async () => { await api.cancel(id); onBack(); })}>Cancel import</Button>
          </div>
        )}
        {(data.status === "running" || data.status === "done") && <ProgressBar data={data} />}
      </section>}
      {data.status === "ready" && <PickerDialog open={choosing} onClose={() => setChoosing(false)} data={data} setData={setData} id={id} run={run} busy={busy} onCancel={onBack} />}
      <SpotifyImportSourceStatuses provider={data.provider} status={data.status} sources={data.sources} />
      {data.failed.length > 0 && (
        <section aria-labelledby="spotify-import-failed" className="space-y-3 rounded-2xl border border-line/50 bg-bg/50 p-5">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <h4 id="spotify-import-failed" className="font-semibold">Couldn’t find these</h4>
            {data.failed.some(retryable) && <Button variant="secondary" disabled={busy} onClick={() => void run(async () => { await api.retryAll(id); reload(); })}>Try all again</Button>}
          </div>
          {note && <p aria-live="polite" className="text-sm text-muted">{note}</p>}
          <ul className="divide-y divide-line/60">{data.failed.map((item) => <FailedItem key={item.id} item={item} onSaved={reload} />)}</ul>
          {more && <Button variant="secondary" onClick={() => setFailedLimit(more)}>Show more</Button>}
        </section>
      )}
    </div>
  );
}

function ProgressBar({ data }: { data: SpotifyImportDetail }) {
  const { imported, pending, failed } = data.counts;
  const total = Math.max(1, imported + pending + failed);
  return <div className="space-y-2">
    <div role="progressbar" aria-label="Import progress" aria-valuemin={0} aria-valuemax={total} aria-valuenow={imported + failed}
      className="flex h-2.5 overflow-hidden rounded-full bg-elevated">
      <div className="bg-action transition-all duration-500" style={{ width: `${(imported / total) * 100}%` }} />
      <div className="bg-warn/70 transition-all duration-500" style={{ width: `${(failed / total) * 100}%` }} />
    </div>
    <p className="text-sm text-muted">{importProgress(data)}</p>
    {data.status === "running" && <p className="text-xs text-faint">You can leave this page. Mint keeps importing in the background.</p>}
  </div>;
}

const plural = (n: number, word: string) => `${n.toLocaleString()} ${word}${n === 1 ? "" : "s"}`;

type StepId = "liked" | "playlists" | "albums" | "review";
const STEP_TITLE: Record<StepId, string> = { liked: "Liked Songs", playlists: "Playlists", albums: "Saved albums", review: "Review" };
const likedHint = (provider: SpotifyImportProvider) => provider === "spotify" ? "Your hearted songs on Spotify, saved as likes in Mint." : "Music you liked there, saved as likes in Mint.";

function ScanningDialog({ provider, onClose }: { provider: SpotifyImportProvider; onClose: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const element = dialog.current;
    if (element && !element.open) element.showModal();
  }, []);
  return (
    <dialog ref={dialog} aria-labelledby="spotify-scan-title" onClose={onClose}
      className="fixed inset-0 m-auto w-[min(calc(100%-1.5rem),30rem)] flex-col items-center gap-4 rounded-3xl border border-line bg-elevated p-8 text-center text-fg shadow-floating backdrop:bg-background/75 open:flex">
      <Loader2 className="size-9 animate-spin text-action" aria-hidden />
      <div role="status" aria-live="polite">
        <h2 id="spotify-scan-title" className="text-2xl font-extrabold tracking-tight">Reading your {providerName(provider)} library</h2>
        <p className="mt-1 text-sm text-muted">Hang tight. Next you’ll choose what to bring into Mint.</p>
      </div>
      <Button variant="quiet" onClick={onClose}>Close</Button>
    </dialog>
  );
}

function PickerDialog({ open, onClose, data, setData, id, run, busy, onCancel }: {
  open: boolean; onClose: () => void; data: SpotifyImportDetail; setData: (value: SpotifyImportDetail) => void; id: string; run: Run; busy: boolean; onCancel: () => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [index, setIndex] = useState(0);
  const [query, setQuery] = useState("");
  const body = useRef<HTMLDivElement>(null);
  const liked = data.sources.filter((source) => source.kind === "liked");
  const playlists = data.sources.filter((source) => source.kind === "playlist");
  const albums = data.sources.filter((source) => source.kind === "album");
  const steps = useMemo<StepId[]>(() => [
    ...(liked.length ? ["liked" as const] : []), ...(playlists.length ? ["playlists" as const] : []), ...(albums.length ? ["albums" as const] : []), "review",
  ], [liked.length, playlists.length, albums.length]);
  const step = steps[Math.min(index, steps.length - 1)]!;
  const last = step === "review";

  useEffect(() => {
    const element = dialog.current;
    if (!element) return;
    if (open && !element.open) element.showModal();
    if (!open && element.open) element.close();
  }, [open]);
  const go = (next: number) => { setIndex(next); setQuery(""); body.current?.scrollTo({ top: 0 }); };

  const chosen = data.sources.filter((source) => source.selected);
  const songs = chosen.reduce((sum, source) => sum + source.total, 0);
  const count = (list: Source[]) => list.filter((source) => source.selected);
  const select = (sources: Source[], selected: boolean) => {
    const ids = sources.filter((source) => source.selected !== selected).map((source) => source.id);
    if (ids.length) void run(async () => setData(await api.select(id, ids, selected)));
  };
  const needle = query.trim().toLowerCase();
  const filter = (list: Source[]) => list.filter((source) => !needle || source.title.toLowerCase().includes(needle) || (source.owner ?? "").toLowerCase().includes(needle));
  const heading = last ? "Ready to import" : STEP_TITLE[step];
  const sub = step === "liked" ? likedHint(data.provider)
    : step === "playlists" ? "Each playlist becomes a playlist in Mint."
      : step === "albums" ? "Albums you’ve saved on Spotify, added to your library."
        : "Here’s what Mint will bring over. You can go back to change anything.";

  const list = step === "playlists" ? playlists : step === "albums" ? albums : [];
  const shown = filter(list);
  const allOn = list.length > 0 && list.every((source) => source.selected);

  return (
    <dialog ref={dialog} aria-labelledby="spotify-picker-title" onClose={onClose}
      onClick={(event) => { if (event.target === event.currentTarget) onClose(); }}
      className="fixed inset-0 m-auto h-[min(92dvh,44rem)] w-[min(calc(100%-1.5rem),36rem)] flex-col overflow-hidden rounded-3xl border border-line bg-elevated p-0 text-fg shadow-floating backdrop:bg-background/75 open:flex">
      <header className="shrink-0 border-b border-line/60 px-5 pb-4 pt-5 sm:px-7">
        <div className="flex items-start justify-between gap-4">
          <div className="min-w-0">
            <p className="text-xs font-semibold text-faint">Import from {providerName(data.provider)} · Step {steps.indexOf(step) + 1} of {steps.length}</p>
            <h2 id="spotify-picker-title" className="mt-1 text-2xl font-extrabold tracking-tight">{heading}</h2>
            <p className="mt-1 text-sm text-muted">{sub}</p>
          </div>
          <button type="button" aria-label="Close" onClick={onClose} className={`grid size-10 shrink-0 place-items-center rounded-full text-xl text-muted hover:bg-hover hover:text-fg ${focus}`}><span aria-hidden>×</span></button>
        </div>
        <ol className="mt-4 flex gap-1.5" aria-label="Steps">
          {steps.map((item, position) => <li key={item} aria-current={item === step ? "step" : undefined} title={STEP_TITLE[item]}
            className={`h-1.5 flex-1 rounded-full transition-colors ${position <= steps.indexOf(step) ? "bg-action" : "bg-line"}`} />)}
        </ol>
      </header>

      <div ref={body} className="min-h-0 flex-1 overflow-y-auto px-5 py-4 sm:px-7">
        {step === "liked" && <div className="space-y-2">
          {liked.map((source) => <Row key={source.id} source={source} busy={busy} onToggle={(on) => select([source], on)} feature />)}
        </div>}
        {(step === "playlists" || step === "albums") && <div className="space-y-3">
          <div className="flex flex-wrap items-center gap-2">
            {list.length > 8 && <div className="relative min-w-0 flex-1">
              <Search className="pointer-events-none absolute left-3 top-1/2 size-4 -translate-y-1/2 text-faint" aria-hidden />
              <input value={query} onChange={(event) => setQuery(event.target.value)} aria-label={`Search ${STEP_TITLE[step].toLowerCase()}`} placeholder="Search"
                className={`block min-h-11 w-full rounded-full bg-bg/60 py-2 pl-9 pr-3 text-sm ring-1 ring-line/60 ${focus}`} />
            </div>}
            <button type="button" disabled={busy} onClick={() => select(needle ? shown : list, needle ? !shown.every((source) => source.selected) : !allOn)}
              className={`min-h-11 shrink-0 rounded-full px-4 text-sm font-semibold text-action hover:bg-action/10 disabled:opacity-50 ${focus}`}>
              {(needle ? shown.length > 0 && shown.every((source) => source.selected) : allOn) ? "Clear all" : needle ? "Select shown" : "Select all"}</button>
          </div>
          <ul className="space-y-1.5">
            {shown.map((source) => <li key={source.id}><Row source={source} busy={busy} onToggle={(on) => select([source], on)} /></li>)}
          </ul>
          {!shown.length && <p className="py-6 text-center text-sm text-muted">Nothing matches “{query}”.</p>}
        </div>}
        {last && <div className="space-y-3">
          {!chosen.length ? <p className="rounded-2xl bg-bg/50 px-4 py-6 text-center text-sm text-muted">Nothing selected yet. Go back and choose something to import.</p> : <>
            <dl className="divide-y divide-line/60 rounded-2xl bg-bg/50 px-4">
              {liked.length > 0 && <Summary label="Liked Songs" value={count(liked).length ? plural(count(liked)[0]!.total, "song") : "Skipped"} />}
              {playlists.length > 0 && <Summary label="Playlists" value={count(playlists).length ? plural(count(playlists).length, "playlist") : "Skipped"} />}
              {albums.length > 0 && <Summary label="Saved albums" value={count(albums).length ? plural(count(albums).length, "album") : "Skipped"} />}
            </dl>
            <p className="text-sm text-muted">About {plural(songs, "song")} in total. Mint finds and downloads them in the background, so you can leave this page. Anything it can’t find is listed afterwards so you can fix it.</p>
          </>}
        </div>}
      </div>

      <footer className="flex shrink-0 items-center justify-between gap-3 border-t border-line/60 bg-elevated px-5 py-4 sm:px-7">
        <div className="min-w-0">
          {index > 0 ? <Button variant="quiet" disabled={busy} onClick={() => go(index - 1)}>Back</Button>
            : <Button variant="quiet" disabled={busy} onClick={() => void run(async () => { await api.cancel(id); onCancel(); })}>Cancel import</Button>}
        </div>
        <div className="flex items-center gap-3">
          {!last && <p aria-live="polite" className="hidden text-xs text-muted sm:block">{chosen.length ? `${plural(chosen.length, "item")} selected` : "Nothing selected"}</p>}
          {last
            ? <Button disabled={!chosen.length || busy} loading={busy} onClick={() => void run(async () => { setData(await api.confirm(id)); onClose(); })}>Import {plural(songs, "song")}</Button>
            : <Button disabled={busy} onClick={() => go(index + 1)}>{count(step === "liked" ? liked : step === "playlists" ? playlists : albums).length === 0 ? "Skip" : "Next"}</Button>}
        </div>
      </footer>
    </dialog>
  );
}

function Summary({ label, value }: { label: string; value: string }) {
  return <div className="flex items-center justify-between gap-3 py-3"><dt className="font-semibold">{label}</dt><dd className={value === "Skipped" ? "text-sm text-faint" : "text-sm text-muted"}>{value}</dd></div>;
}

function Row({ source, busy, onToggle, feature }: { source: Source; busy: boolean; onToggle: (selected: boolean) => void; feature?: boolean }) {
  return <label className={`flex cursor-pointer items-center gap-3 rounded-xl px-3 py-2.5 transition hover:bg-hover ${source.selected ? "bg-action/10 ring-1 ring-action/40" : feature ? "bg-bg/50 ring-1 ring-line/50" : ""}`}>
    <span className={`grid shrink-0 place-items-center rounded-lg ${feature ? "size-11 bg-action text-action-ink" : "size-9 bg-elevated text-muted"}`}>
      {feature ? <Heart className="size-5" aria-hidden /> : source.kind === "album" ? <Disc3 className="size-4" aria-hidden /> : <ListMusic className="size-4" aria-hidden />}
    </span>
    <span className="min-w-0 flex-1">
      <span className="block truncate font-semibold">{source.title}</span>
      <span className="block truncate text-xs text-muted">{plural(source.total, "song")}{source.owner ? ` · ${source.owner}` : ""}</span>
    </span>
    <input type="checkbox" className="size-5 shrink-0 accent-[var(--color-action)]" checked={source.selected} disabled={busy} aria-label={`Import ${source.title}`}
      onChange={(event) => onToggle(event.target.checked)} />
  </label>;
}

export function SpotifyImportSourceStatuses({ provider, status, sources }: Pick<SpotifyImportDetail, "provider" | "status" | "sources">) {
  const name = providerName(provider);
  const affected = status === "ready" ? [] : sources.filter((source) => source.error || !["ready", "fetched"].includes(source.state));
  const hasFailure = affected.some((source) => source.error || ["failed", "unavailable", "rate_limited"].includes(source.state));
  const statusText = {
    ready: "Ready", fetched: `Read from ${name}`, pending: `Reading from ${name}`, empty: "Nothing to import",
    unavailable: "Unavailable", rate_limited: `${name} is limiting requests`, failed: "Couldn't be read",
  } as const;
  return <section aria-live="polite" aria-atomic="false">
    {affected.length > 0 && <div className="space-y-3 border-t border-line pt-4">
      <h4 className="font-semibold">{name} source status</h4>
      <ul className="divide-y divide-line">
        {affected.map((source) => <li key={source.id} className="space-y-1 py-2">
          <p className="break-words font-semibold">{source.title}</p>
          <p className="text-sm text-muted">{sourceKindLabel(source.kind)} · {statusText[source.state]}{source.error ? ` · ${source.error}` : ""}</p>
        </li>)}
      </ul>
      {hasFailure && <p className="text-sm text-muted">Start a new import to try reading these sources again.</p>}
    </div>}
  </section>;
}

type Missed = SpotifyImportDetail["failed"][number];
/** A song nobody is named for can't be matched, only found by hand. */
const retryable = (item: Missed) => item.canRetry && item.artists.length > 0;

function FailedItem({ item, onSaved }: { item: Missed; onSaved: () => void }) {
  const [finding, setFinding] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const fileInput = useRef<HTMLInputElement>(null);
  const act = async (action: () => Promise<unknown>, fallback: string) => {
    setBusy(true); setError(null);
    try { await action(); onSaved(); } catch (reason) { setError(message(reason, fallback)); } finally { setBusy(false); }
  };
  return (
    <li className="space-y-2 py-3">
      <p className="font-semibold">{item.title}</p>
      <p className="text-sm text-muted">{[item.artists.join(", "), item.album].filter(Boolean).join(" · ")}</p>
      {item.reason && <p className="text-sm text-muted">{item.reason}</p>}
      <div className="flex flex-wrap gap-2">
        {item.canAttachSource && <Button variant="secondary" disabled={busy} onClick={() => setFinding(true)}>Find it<span className="sr-only"> · {item.title}</span></Button>}
        {retryable(item) && <Button variant="quiet" disabled={busy} onClick={() => void act(() => api.retry(item.id), "That couldn’t be retried. Try again.")}>Try again</Button>}
        {item.canAttachSource && <>
            <Button variant="quiet" disabled={busy} onClick={() => fileInput.current?.click()}>Upload a file<span className="sr-only"> for {item.title}</span></Button>
            <input ref={fileInput} type="file" accept="audio/*" hidden aria-label={`Audio file for ${item.title}`} onChange={(event) => {
              const file = event.target.files?.[0];
              event.target.value = "";
              if (file) void act(() => api.upload(item.id, file), "That file couldn’t be uploaded.");
            }} />
        </>}
      </div>
      {finding && <Dialog open onOpenChange={setFinding} title={`Find “${item.title}”`}>
        <AddSongs heading="" autoFocus existing={new Set()} initialQuery={[item.artists[0], item.title].filter(Boolean).join(" ")}
          onAdd={async ([trackId]) => { await api.pick(item.id, trackId!); setFinding(false); onSaved(); }} />
      </Dialog>}
      {error && <p role="alert" className="text-sm text-danger">{error}</p>}
    </li>
  );
}
