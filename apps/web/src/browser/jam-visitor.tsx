import { useCallback, useEffect, useRef, useState } from "react";
import { Check, Loader2, Plus, Search, Users } from "lucide-react";
import { Artwork } from "@/components/artwork";
import { Button, ExplicitMark, Skeleton } from "@/components/ui/primitives";
import { JamError, addToVisitedJam, searchVisitedJam, visitJam, type VisitorSearch } from "./jam-api";
import { jamPath, type JamVisit } from "./jam-state";
import Link from "./link";
import { navigate } from "./navigation";

const NAME_KEY = "mint:jam-visitor";
const savedName = () => { try { return localStorage.getItem(NAME_KEY) ?? ""; } catch { return ""; } };
const message = (error: unknown) => error instanceof JamError ? error.message : "Check your connection and try again.";

function Song({ song, children }: { song: { title: string; artist: string; artworkUrl: string | null; explicit?: boolean }; children?: React.ReactNode }) {
  return <li className="flex min-h-14 items-center gap-3 rounded-control p-2">
    <Artwork track={{ artworkUrl: song.artworkUrl ?? "" }} className="size-11 rounded" />
    <span className="min-w-0 flex-1">
      <span className="block truncate text-sm font-semibold">{song.title}</span>
      <span className="block truncate text-xs text-muted">{song.explicit && <ExplicitMark />}{song.artist}</span>
    </span>
    {children}
  </li>;
}

function AddSongs({ code, name, added }: { code: string; name: string; added: () => void }) {
  const [typed, setTyped] = useState("");
  const [found, setFound] = useState<VisitorSearch & { query: string } | null>(null);
  const [songs, setSongs] = useState<Record<string, "adding" | "added">>({});
  const [searchError, setSearchError] = useState(""), [addError, setAddError] = useState("");
  const [attempt, setAttempt] = useState(0);
  const query = typed.trim();
  useEffect(() => {
    if (!query) return;
    const controller = new AbortController();
    const timer = setTimeout(() => {
      searchVisitedJam(code, query, controller.signal).then((result) => { setFound({ ...result, query }); setSearchError(""); })
        .catch((error: unknown) => { if (!controller.signal.aborted) setSearchError(message(error)); });
    }, 300);
    return () => { clearTimeout(timer); controller.abort(); };
  }, [code, query, attempt]);
  const add = async (trackId: string) => {
    setAddError("");
    setSongs((previous) => ({ ...previous, [trackId]: "adding" }));
    try {
      await addToVisitedJam(code, name, trackId);
      setSongs((previous) => ({ ...previous, [trackId]: "added" }));
    } catch (error) {
      setSongs(({ [trackId]: _, ...rest }) => rest);
      setAddError(message(error));
    }
    added();
  };
  const searching = !!query && !searchError && found?.query !== query;
  return <section aria-label="Add songs">
    <label className="relative block">
      <span className="sr-only">Search for a song</span>
      <Search className="pointer-events-none absolute left-4 top-1/2 size-5 -translate-y-1/2 text-muted" aria-hidden />
      <input type="search" value={typed} maxLength={100} onChange={(event) => { setTyped(event.target.value); setSearchError(""); }} placeholder="Find a song to add"
        className="h-12 w-full rounded-full bg-elevated pl-12 pr-12 outline-offset-2 placeholder:text-faint" />
      {searching && <Loader2 className="absolute right-4 top-1/2 size-4 -translate-y-1/2 animate-spin text-muted" aria-label="Searching" />}
    </label>
    {addError && <p role="alert" className="mt-3 text-sm text-danger">{addError}</p>}
    {query && (searchError ? <p role="alert" className="mt-4 text-sm text-danger">{searchError} <button type="button" className="min-h-11 underline" onClick={() => { setSearchError(""); setAttempt((value) => value + 1); }}>Try again</button></p>
      : found && <>
        {!found.tracks.length && !searching && <p role="status" className="py-6 text-center text-sm text-muted">No songs found. Try the artist’s name.</p>}
        <ul aria-label="Songs found" className={`mt-3 ${searching ? "opacity-50" : ""}`}>
          {found.tracks.map((track) => {
            const state = songs[track.id];
            return <Song key={track.id} song={track}>
              <button type="button" disabled={!!state} onClick={() => void add(track.id)} aria-label={state === "added" ? `${track.title} added` : `Add ${track.title}`}
                className={`grid size-11 shrink-0 place-items-center rounded-full ${state === "added" ? "text-mint" : "bg-mint/15 text-mint hover:bg-mint/25"}`}>
                {state === "added" ? <Check className="size-5" aria-hidden /> : state ? <Loader2 className="size-5 animate-spin" aria-hidden /> : <Plus className="size-5" aria-hidden />}
              </button>
            </Song>;
          })}
        </ul>
        {found.nextCursor && !searching && <p className="mt-2 text-center text-sm text-muted">Not here? Add the artist’s name.</p>}
      </>)}
  </section>;
}

/** The invite page for someone without an account: type a name, add songs. The Jam plays on the members' devices. */
export function JamVisitor({ code }: { code: string }) {
  const [view, setView] = useState<Extract<JamVisit, { open: true }> | "loading" | "ended">("loading");
  const [error, setError] = useState("");
  const [name, setName] = useState(savedName), [naming, setNaming] = useState(!name);
  const inside = useRef(false);
  const signIn = `/login?${new URLSearchParams({ next: jamPath(code) })}`;
  const refresh = useCallback(async (signal?: AbortSignal) => {
    try {
      const next = await visitJam(code, signal);
      if (signal?.aborted) return;
      setError("");
      if (next.open) { inside.current = true; setView(next); }
      else if (inside.current) setView("ended");
      else navigate(signIn, true);
    } catch (failure) {
      if (signal?.aborted) return;
      if (failure instanceof JamError && failure.status === 404) setView("ended");
      else setError(message(failure));
    }
  }, [code, signIn]);
  const ended = view === "ended";
  useEffect(() => {
    if (ended) return;
    const controller = new AbortController();
    const look = () => { if (document.visibilityState === "visible") void refresh(controller.signal); };
    queueMicrotask(look);
    const timer = setInterval(look, 8000);
    document.addEventListener("visibilitychange", look);
    return () => { controller.abort(); clearInterval(timer); document.removeEventListener("visibilitychange", look); };
  }, [refresh, ended]);

  if (view === "ended") return <div className="mx-auto flex max-w-md flex-col items-center px-5 py-16 text-center">
    <div aria-hidden className="grid size-20 place-items-center rounded-full bg-surface text-muted"><Users className="size-9" /></div>
    <h1 className="mt-6 text-3xl font-bold tracking-tight">This Jam has ended</h1>
    <p className="mt-2 text-muted">Or it’s closed to visitors now. Ask for a new invite.</p>
  </div>;
  if (view === "loading") return <div className="mx-auto flex max-w-md flex-col items-center gap-4 px-5 py-16 text-center">
    {error ? <><p role="alert">{error}</p><Button onClick={() => { setError(""); void refresh(); }}>Try again</Button></>
      : <div role="status" className="flex flex-col items-center gap-3"><span className="sr-only">Looking up the Jam…</span><Skeleton className="h-9 w-56" /><Skeleton className="h-5 w-36" /></div>}
  </div>;
  const current = view.queue.find((song) => song.current), next = view.queue.filter((song) => !song.current);
  return <div className="mx-auto max-w-md space-y-8 px-5 py-10">
    <header className="text-center">
      <p className="text-sm font-semibold uppercase tracking-wide text-mint">You’re invited to a Jam</p>
      <h1 className="mt-2 text-3xl font-bold tracking-tight">{view.name}</h1>
      <p className="mt-1 text-muted">Hosted by {view.hostName}</p>
    </header>
    {error && <p role="alert" className="text-center text-sm text-warn">{error}</p>}
    {naming ? <form className="space-y-3" onSubmit={(event) => {
      event.preventDefault();
      const typed = name.trim();
      if (!typed) return;
      setName(typed); setNaming(false);
      try { localStorage.setItem(NAME_KEY, typed); } catch { /* Asked again next time. */ }
    }}>
      <label className="block"><span className="text-sm font-semibold">Your name</span>
        <input autoFocus value={name} maxLength={30} autoComplete="given-name" onChange={(event) => setName(event.target.value)}
          className="mt-2 h-12 w-full rounded-control bg-elevated px-4 outline-offset-2" /></label>
      <Button type="submit" size="lg" className="w-full" disabled={!name.trim()}>Add songs</Button>
    </form> : <div>
      <AddSongs code={code} name={name} added={() => void refresh()} />
      <p className="mt-2 text-center text-sm text-muted">Adding as {name} · <button type="button" className="min-h-11 underline hover:text-fg" onClick={() => setNaming(true)}>Change</button></p>
    </div>}
    {current && <section aria-labelledby="jam-now"><h2 id="jam-now" className="mb-1 font-semibold">{view.playing ? "Now playing" : "Paused"}</h2>
      <ul><Song song={current}><span className="jam-eq" aria-hidden data-paused={view.playing ? undefined : ""}><i /><i /><i /></span></Song></ul></section>}
    <section aria-labelledby="jam-next"><h2 id="jam-next" className="mb-1 font-semibold">Up next</h2>
      {next.length ? <ul>{next.map((song) => <Song key={song.entryId} song={song}><span className="max-w-24 truncate text-xs text-muted">{song.addedBy}</span></Song>)}</ul>
        : <p className="text-sm text-muted">Nothing yet. Add the first one.</p>}
    </section>
    <p className="text-center text-sm text-muted">Have an account? <Link href={signIn} className="font-semibold text-fg hover:underline">Sign in to listen along</Link></p>
  </div>;
}
