import { useCallback, useEffect, useRef, useState } from "react";
import { Loader2, Pause, Play } from "lucide-react";
import { Artwork } from "@/components/artwork";
import { usePlayer } from "@/components/app/player";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { Dialog } from "@/components/ui/interactive";
import { Button, ExplicitMark, Skeleton } from "@/components/ui/primitives";
import { useToast } from "@/components/ui/toast";
import { registerAdminActions, type RemovalTarget } from "@/lib/browser-actions";
import { formatBytes, formatDuration } from "@/lib/format";

/** Sent once songs are gone, so pages showing them load again. */
export const SONGS_REMOVED = "mint:songs-removed";

export type SongUsage = { songs: number; bytes: number; /** In a music folder or uploaded by a member, so not Mint's to delete. */ kept: number; likes: number; playlists: number; listeners: number };
type Version = { videoId: string; title: string; artist: string; album: string | null; durationSec: number; explicit: boolean; artworkUrl: string | null; inMint: boolean };
type Versions = { title: string; artist: string; pending: boolean; ready: boolean; previews: boolean; error: string | null; versions?: Version[] };
type Song = { id: string; title: string; artist?: string | null };

const message = (failure: unknown) => failure instanceof Error ? failure.message : "Try again.";

async function ask(path: string, data?: object, signal?: AbortSignal) {
  const response = await fetch(`/api/admin/songs/${path}`, { method: data ? "POST" : "GET", credentials: "same-origin", mode: "cors", cache: "no-store", signal,
    ...(data ? { headers: { "content-type": "application/json" }, body: JSON.stringify(data) } : {}) })
    .catch((failure: unknown) => { throw signal?.aborted ? failure : new Error("Mint can’t be reached. Check your connection and try again."); });
  if (response.status === 401) window.dispatchEvent(new Event("mint:session-expired"));
  if (!response.ok) {
    const body = await response.json().catch(() => null) as { error?: string } | null;
    throw new Error(body?.error ?? `Request failed (${response.status})`);
  }
  return response;
}

const removal = (target: RemovalTarget) => "song" in target ? { song: target.song } : "album" in target ? { album: target.album } : { unused: true };
export async function songUsage(target: RemovalTarget): Promise<SongUsage> {
  const query = new URLSearchParams(Object.entries(removal(target)).map(([key, value]) => [key, String(value)]));
  return (await ask(`removal?${query}`)).json();
}

const count = (n: number, one: string, many = `${one}s`) => `${n.toLocaleString("en-US")} ${n === 1 ? one : many}`;

/** Who would miss these songs, in one plain line. */
export function missedBy({ songs, likes, playlists, listeners }: SongUsage) {
  const uses = [listeners && `${count(listeners, "person", "people")} played`, likes && `${count(likes, "person", "people")} liked`].filter(Boolean).join(" and ");
  const it = songs === 1 ? "it" : "them";
  const parts = [uses && `${uses} ${it}`, playlists && `${songs === 1 ? "it’s" : "they’re"} in ${count(playlists, "playlist")}`].filter(Boolean).join(", and ");
  return parts ? `${parts[0]!.toUpperCase()}${parts.slice(1)}.` : `Nobody has played, liked or saved ${it}.`;
}

/** Mount once for administrators: the dialogs behind "Pick another version" and "Remove from Mint". */
export function SongAdminHost() {
  const [song, setSong] = useState<Song | null>(null);
  const [target, setTarget] = useState<RemovalTarget | null>(null);
  useEffect(() => registerAdminActions({ versions: setSong, remove: setTarget }), []);
  return <>
    <Dialog open={!!song} onOpenChange={(open) => { if (!open) setSong(null); }} title="Pick another version">
      {song && <VersionPicker key={song.id} song={song} />}</Dialog>
    {target && <RemoveSongs target={target} close={() => setTarget(null)} />}
  </>;
}

function VersionPicker({ song }: { song: Song }) {
  const { showToast } = useToast();
  const [view, setView] = useState<Versions | null>(null);
  const [error, setError] = useState("");
  const [picking, setPicking] = useState<string | null>(null);
  const [done, setDone] = useState(false);
  const preview = usePreview();
  const path = `${encodeURIComponent(song.id)}/versions`;
  const load = useCallback(async () => {
    setError("");
    try { setView(await (await ask(path)).json() as Versions); } catch (failure) { setError(message(failure)); }
  }, [path]);
  useEffect(() => { void load(); }, [load]);

  const waiting = !!view?.pending;
  useEffect(() => {
    if (!waiting) return;
    const timer = window.setInterval(() => {
      void ask(`${path}?status`).then((response) => response.json() as Promise<Versions>).then((next) => {
        if (next.pending) return;
        setView((old) => ({ ...old, ...next }));
        if (!next.ready && !next.error) setError("That version didn’t arrive. Try another one.");
        if (next.ready && !next.error) { setDone(true); showToast("The new version is here", "success"); window.dispatchEvent(new Event("mint:music-changed")); }
      }, () => undefined);
    }, 3000);
    return () => window.clearInterval(timer);
  }, [waiting, path, showToast]);

  const pick = async (version: Version) => {
    setPicking(version.videoId); setError(""); preview.stop();
    try {
      await ask(path, { videoId: version.videoId });
      setView((old) => old && { ...old, pending: true, error: null });
    } catch (failure) { setError(message(failure)); }
    finally { setPicking(null); }
  };

  const problem = error || (waiting ? "" : view?.error);
  return <div className="space-y-4">
    <p className="truncate text-sm text-muted">{[song.title, song.artist].filter(Boolean).join(" — ")}</p>
    {problem && <p role="alert" className="flex flex-wrap items-center gap-3 text-sm text-danger">{problem}
      {!view && <Button size="sm" variant="secondary" onClick={() => void load()}>Try again</Button>}</p>}
    {!view && !error && <div aria-busy aria-label="Looking for versions" className="space-y-2">{[0, 1, 2].map((key) => <Skeleton key={key} className="h-16 w-full rounded-lg" />)}</div>}
    {waiting ? <p role="status" className="flex items-center gap-3 py-6 text-sm"><Loader2 className="size-5 shrink-0 animate-spin text-action" aria-hidden />
        Getting the version you picked. You can close this; until it’s here the song plays as before.</p>
      : done ? <p role="status" className="py-6 text-sm">Done. Everyone hears the new version from now on.</p>
      : view && <>
        {view.versions?.length ? <ul className="-mx-2">{view.versions.map((version) => {
          const playing = preview.id === version.videoId;
          return <li key={version.videoId} className="flex items-center gap-3 rounded-lg p-2 hover:bg-hover">
            {view.previews ? <button type="button" aria-label={`${playing && preview.state !== "ready" ? "Stop" : "Listen to"} ${version.title}${version.album ? `, ${version.album}` : ""}`} onClick={() => preview.toggle(version.videoId)}
              className="relative size-12 shrink-0 overflow-hidden rounded focus-visible:outline-2 focus-visible:outline-mint">
              <Artwork track={{ artworkUrl: version.artworkUrl ?? "" }} className="size-12" />
              <span className="absolute inset-0 grid place-items-center bg-black/50 text-white" aria-hidden>
                {playing && preview.state === "loading" ? <Loader2 className="size-5 animate-spin" /> : playing && preview.state === "playing" ? <Pause className="size-5 fill-current" /> : <Play className="size-5 fill-current" />}</span>
            </button> : <Artwork track={{ artworkUrl: version.artworkUrl ?? "" }} className="size-12 shrink-0 rounded" />}
            <div className="min-w-0 flex-1"><p className="line-clamp-2 text-sm font-semibold">{version.title}</p>
              <p className="truncate text-xs text-muted">{version.explicit && <ExplicitMark />}{[version.album ?? version.artist, formatDuration(version.durationSec)].join(" · ")}</p></div>
            {version.inMint ? <span className="shrink-0 text-xs text-muted">Already in Mint</span>
              : <Button size="sm" variant="secondary" loading={picking === version.videoId} disabled={!!picking} onClick={() => void pick(version)}>Use this</Button>}
          </li>;
        })}</ul> : <p className="py-6 text-sm text-muted">No other versions were found.</p>}
        {preview.error && <p role="alert" className="text-sm text-danger">{preview.error}</p>}
        <p className="text-xs text-muted">It changes for everyone. Likes and playlists stay.</p>
      </>}
  </div>;
}

/** Plays one version at a time, outside the listening queue. Music that was playing pauses. */
function usePreview() {
  const player = usePlayer();
  const audio = useRef<HTMLAudioElement | null>(null), request = useRef<AbortController | null>(null);
  const loaded = useRef(new Map<string, string>());
  const [now, setNow] = useState<{ id: string | null; state: "loading" | "playing" | "ready"; error: string }>({ id: null, state: "ready", error: "" });
  const stop = useCallback(() => {
    request.current?.abort(); audio.current?.pause();
    setNow({ id: null, state: "ready", error: "" });
  }, []);
  useEffect(() => {
    const urls = loaded.current;
    return () => { request.current?.abort(); audio.current?.pause(); for (const url of urls.values()) URL.revokeObjectURL(url); urls.clear(); };
  }, []);
  const toggle = async (id: string) => {
    if (now.id === id && now.state !== "ready") return stop();
    stop();
    const current = request.current = new AbortController();
    if (player?.state.playing) void player.command({ action: "pause" });
    setNow({ id, state: "loading", error: "" });
    try {
      let url = loaded.current.get(id);
      if (!url) {
        const song = await (await ask(`preview/${encodeURIComponent(id)}`, undefined, current.signal)).blob();
        if (current.signal.aborted) return;
        url = URL.createObjectURL(song);
        loaded.current.set(id, url);
      }
      const element = audio.current ??= new Audio();
      element.src = url;
      element.onended = () => setNow({ id: null, state: "ready", error: "" });
      await element.play();
      if (!current.signal.aborted) setNow({ id, state: "playing", error: "" });
    } catch (failure) {
      if (current.signal.aborted) return;
      // Some browsers want another tap once loading took a while. It is loaded by then.
      const blocked = failure instanceof DOMException && failure.name === "NotAllowedError";
      setNow({ id, state: "ready", error: blocked ? "Press play again to listen." : failure instanceof DOMException ? "This browser can’t play that version." : message(failure) });
    }
  };
  return { ...now, stop, toggle: (id: string) => void toggle(id) };
}

function RemoveSongs({ target, close }: { target: RemovalTarget; close: () => void }) {
  const { showToast } = useToast();
  const [usage, setUsage] = useState<SongUsage | null>(null);
  const [error, setError] = useState("");
  const [removed, setRemoved] = useState<number | null>(null);
  useEffect(() => {
    let active = true;
    void songUsage(target).then((next) => { if (active) setUsage(next); }, (failure: unknown) => { if (active) setError(message(failure)); });
    return () => { active = false; };
  }, [target]);
  const unused = "unused" in target;

  const run = async () => {
    let total = 0;
    setError(""); setRemoved(0);
    try {
      for (let more = true; more;) {
        const result = await (await ask("removal", removal(target))).json() as { removed: number; more: boolean };
        total += result.removed; more = result.more;
        setRemoved(total);
      }
      showToast(total ? `${count(total, "song")} removed` : "Nothing was left to remove", total ? "success" : "neutral");
      close();
    } catch (failure) { setError(message(failure)); setRemoved(null); }
    if (total) { window.dispatchEvent(new Event("mint:music-changed")); window.dispatchEvent(new Event(SONGS_REMOVED)); }
  };

  const nothing = usage?.songs === 0;
  const kept = usage?.kept ? `${usage.songs ? count(usage.kept, "other song") : "This"} plays from a music folder or a member’s upload, which Mint leaves alone.` : "";
  return <ConfirmDialog open onClose={close} title={unused ? "Clear unused songs?" : `Remove “${target.title}”?`}
    confirmLabel={removed !== null ? "Removing…" : usage && usage.songs > 1 ? `Remove ${count(usage.songs, "song")}` : "Remove"} busy={removed !== null} disabled={!usage || nothing} onConfirm={run}
    description={<div className="space-y-2" aria-live="polite">
      {usage && (nothing ? <p>{kept || "Nothing here can be removed."}</p> : <>
        <p>{unused ? `${count(usage.songs, "song")} that nobody played, liked or saved in their first month here.` : missedBy(usage)}{usage.bytes > 0 && ` This frees ${formatBytes(usage.bytes)}.`}</p>
        {!unused && <p>It also leaves everyone’s likes, playlists and history. You can add it again later.</p>}
        {kept && <p>{kept}</p>}</>)}
      {!usage && !error && <p>Checking who uses {unused ? "them" : "it"}…</p>}
      {!!removed && <p className="tabular-nums">{count(removed, "song")} removed so far</p>}
      {error && <p role="alert" className="text-danger">{error}</p>}</div>} />;
}
