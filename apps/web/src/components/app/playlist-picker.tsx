"use client";

import { useEffect, useMemo, useState, useSyncExternalStore } from "react";
import { useRouter } from "@/browser/navigation";
import { Check, ListMusic, Plus, Search } from "lucide-react";
import { coverUrls } from "@mint/client/library";
import { PlaylistCover } from "@/components/artwork";
import { Dialog } from "@/components/ui/interactive";
import { useToast } from "@/components/ui/toast";
import { addToPlaylist, createPlaylist, editablePlaylists, listPlaylists, nextPlaylistTitle, playlistTrackIds, type PlaylistSummary } from "./playlists";

export type PlaylistTarget = {
  /** Song or album title, used for the dialog and to name a new playlist. */
  title: string;
  /** Library track IDs to add, resolved when a playlist is chosen (songs not in the library are added first). */
  trackIds: () => Promise<string[]>;
  /** Already-known library IDs, used to mark playlists that contain the song. */
  knownTrackIds?: string[];
  /** The playlist the songs come from, which is not offered. */
  from?: string;
  /** Name a new playlist after the song (single songs) instead of "My Playlist #n". */
  nameNewAfterTitle?: boolean;
};

let current: PlaylistTarget | null = null;
const listeners = new Set<() => void>();
const emit = () => { for (const listener of listeners) listener(); };
const subscribe = (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; };

/** Opens the shared "Add to playlist" picker (rendered once by `PlaylistPickerHost`). */
export function openPlaylistPicker(target: PlaylistTarget) {
  current = target;
  emit();
}
function closePicker() {
  current = null;
  emit();
}

const containsCheckLimit = 20;

export function PlaylistPickerHost() {
  const target = useSyncExternalStore(subscribe, () => current, () => null);
  if (!target) return null;
  return <PlaylistPicker key={`${target.title}:${target.knownTrackIds?.join(",") ?? ""}`} target={target} />;
}

function PlaylistPicker({ target }: { target: PlaylistTarget }) {
  const router = useRouter();
  const { showToast } = useToast();
  const [playlists, setPlaylists] = useState<PlaylistSummary[] | null>(null);
  const [error, setError] = useState("");
  const [query, setQuery] = useState("");
  const [contains, setContains] = useState<ReadonlySet<string>>(new Set());
  const [busy, setBusy] = useState(false);
  const known = target.knownTrackIds;

  useEffect(() => {
    let active = true;
    void listPlaylists().then(async (list) => {
      if (!active) return;
      const editable = editablePlaylists(list).filter((playlist) => playlist.id !== target.from);
      setPlaylists(editable);
      if (!known?.length) return;
      // Bounded: the collections list has no "contains this song" field, so check recent playlists only.
      const checks = await Promise.all(editable.slice(0, containsCheckLimit).map(async (playlist) => {
        const ids = await playlistTrackIds(playlist.id).catch(() => new Set<string>());
        return known.every((id) => ids.has(id)) ? playlist.id : null;
      }));
      if (active) setContains(new Set(checks.filter((id): id is string => !!id)));
    }).catch((failure: unknown) => { if (active) setError(failure instanceof Error ? failure.message : "Your playlists could not load."); });
    return () => { active = false; };
  }, [known, target.from]);

  const visible = useMemo(() => {
    const needle = query.trim().toLocaleLowerCase();
    return (playlists ?? []).filter((playlist) => !needle || playlist.title.toLocaleLowerCase().includes(needle));
  }, [playlists, query]);

  const songs = async () => {
    const ids = await target.trackIds();
    if (!ids.length) throw new Error("There are no songs to add.");
    return ids;
  };
  const add = async (playlist: { id: string; title: string }) => {
    await addToPlaylist(playlist.id, await songs());
    showToast(`Added to ${playlist.title}`, "success", { label: "View", onAction: () => router.push(`/app/collection/${encodeURIComponent(playlist.id)}`) });
  };
  const run = (action: () => Promise<void>) => {
    if (busy) return;
    setBusy(true);
    closePicker();
    void action().catch((failure: unknown) => showToast(failure instanceof Error ? failure.message : "That couldn’t be added. Try again.", "error"))
      .finally(() => setBusy(false));
  };
  const choose = (playlist: PlaylistSummary) => {
    if (contains.has(playlist.id)) {
      closePicker();
      showToast(`Already in ${playlist.title}`, "neutral", { label: "Add anyway", onAction: () => add(playlist) });
      return;
    }
    run(() => add(playlist));
  };
  const createNew = () => run(async () => {
    const title = target.nameNewAfterTitle && target.title.trim() ? target.title : nextPlaylistTitle((playlists ?? []).map((playlist) => playlist.title));
    const ids = await songs();
    const created = await createPlaylist(title);
    await addToPlaylist(created.id, ids);
    showToast(`Added to ${created.title}`, "success", { label: "View", onAction: () => router.push(`/app/collection/${encodeURIComponent(created.id)}`) });
  });

  const row = "flex min-h-14 w-full items-center gap-3 rounded-control px-2 py-2 text-left hover:bg-hover focus-visible:outline-2 focus-visible:outline-mint disabled:opacity-50";
  return <Dialog open onOpenChange={(open) => { if (!open) closePicker(); }} title="Add to playlist" className="playlist-picker">
    <p className="-mt-3 mb-4 truncate text-sm text-muted">{target.title}</p>
    <label className="relative mb-3 block">
      <span className="sr-only">Find a playlist</span>
      <Search className="pointer-events-none absolute left-3 top-1/2 size-4 -translate-y-1/2 text-muted" aria-hidden />
      <input type="search" value={query} onChange={(event) => setQuery(event.target.value)} placeholder="Find a playlist" autoFocus
        className="ui-field min-h-11 w-full rounded-full bg-hover pl-9 pr-4 text-sm" />
    </label>
    <ul aria-label="Playlists" className="max-h-[min(50dvh,24rem)] overflow-y-auto">
      <li><button type="button" className={row} disabled={busy} onClick={createNew}>
        <span className="grid size-10 shrink-0 place-items-center rounded bg-hover"><Plus className="size-5" aria-hidden /></span>
        <span className="font-semibold">New playlist</span>
      </button></li>
      {visible.map((playlist) => {
        const inside = contains.has(playlist.id);
        return <li key={playlist.id}><button type="button" className={row} disabled={busy} onClick={() => choose(playlist)}
          aria-label={inside ? `${playlist.title} (already added)` : playlist.title}>
          <PlaylistCover urls={coverUrls(playlist)} icon={<ListMusic className="size-5" />} className="size-10 rounded" />
          <span className="min-w-0 flex-1 truncate">{playlist.title}</span>
          {inside && <Check className="size-5 shrink-0 text-mint" aria-hidden />}
        </button></li>;
      })}
    </ul>
    {!playlists && !error && <p role="status" className="px-2 py-3 text-sm text-muted">Loading playlists…</p>}
    {playlists && !visible.length && query.trim() && <p className="px-2 py-3 text-sm text-muted">No playlists match “{query.trim()}”.</p>}
    {error && <p role="alert" className="px-2 py-3 text-sm text-warn">{error}</p>}
  </Dialog>;
}
