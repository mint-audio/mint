import React, { useCallback, useEffect, useRef, useState } from "react";
import type { TrackView } from "@mint/core/events";
import { coverUrls } from "@mint/client/library";
import { allBlocked, playlistBlockDone, playlistBlockLabel, playlistBlockPath } from "@mint/client/taste";
import { memberPath } from "@mint/client/links";
import { canEditPlaylist } from "@mint/client/playlists";
import { Check, ListMusic, Pencil, Play, Plus, Search, SlidersHorizontal, UserPlus } from "lucide-react";
import { Artwork, PlaylistCover } from "@/components/artwork";
import { ExplicitMark } from "@/components/ui/primitives";
import { useActionMenu, type ActionMenuItem } from "@/components/app/action-menu";
import { trackPlayerItem } from "@/lib/player-protocol";
import { PlaylistShelves } from "./features/shelf";
import { MusicTrackList, CollectionHeader, PlaylistActions, PlaylistByline, playlistTitle } from "@/components/app/music-track-list";
import { usePlayer } from "@/components/app/player";
import { addToPlaylist, createPlaylist, listPlaylists, nextPlaylistTitle } from "@/components/app/playlists";
import { useLikes } from "@/components/app/likes-store";
import { useToast } from "@/components/ui/toast";
import { shuffled } from "@/lib/browser-catalog";
import { formatDuration } from "@/lib/format";
import { musicRequest, onlyLike } from "@/lib/music-client";
import { findSongs } from "./find-music";
import { PagesFooter, useInfinitePages, useLoadAllWhile } from "./infinite-pages";
import { useImportStore } from "./imports";
import Link from "./link";
import { navigate } from "./navigation";
import type { SongSort } from "@mint/client/playback";
import {
  changePlaylist, errorMessage, loadPlaylistPage, pillButton, playlistHref, SongSortSelect, usePlaylistMenu, type PlaylistDetail, type PlaylistPage,
} from "./playlist-actions";
import { Avatar } from "./people";
import { EnhanceButton, EnhancedRowActions, EnhancePanel, isEnhanced, mixEntries, useEnhance } from "./playlist-mix";
import { SmartRulesDialog, SmartStarts } from "./smart-playlist";

export function totalDuration(seconds: number) {
  const hours = Math.floor(seconds / 3600), minutes = Math.floor((seconds % 3600) / 60);
  if (hours) return `${hours} hr ${minutes} min`;
  return minutes ? `${minutes} min ${Math.floor(seconds % 60)} sec` : `${Math.floor(seconds)} sec`;
}

/** Click-to-edit text: Enter saves, Escape cancels. */
function EditableText({ value, label, placeholder, multiline, maxLength, onSave, className, children, editable = true }: {
  editable?: boolean; value: string; label: string; placeholder?: string; multiline?: boolean; maxLength: number;
  onSave: (value: string) => Promise<void>; className?: string; children: React.ReactNode;
}) {
  const [draft, setDraft] = useState<string | null>(null);
  const [error, setError] = useState("");
  const save = async () => {
    if (draft === null) return;
    const next = draft.trim();
    if ((!next && !multiline) || next === value) { setDraft(null); return; }
    try { await onSave(next); setDraft(null); setError(""); } catch (failure) { setError(errorMessage(failure)); }
  };
  if (!editable) return <div className={className}>{children}</div>;
  if (draft === null) return <div className={`group/edit flex max-w-full items-center gap-1 ${className ?? ""}`}>
    <div className="min-w-0 cursor-text rounded-control decoration-muted/60 decoration-dashed underline-offset-8 group-hover/edit:underline" onClick={() => setDraft(value)}>{children}</div>
    <button type="button" aria-label={`Edit ${label.toLowerCase()}`} title={`Edit ${label.toLowerCase()}`} onClick={() => setDraft(value)}
      className="grid size-11 shrink-0 place-items-center rounded-full text-muted hover:bg-hover hover:text-fg focus-visible:outline-2 focus-visible:outline-mint opacity-60 group-hover/edit:opacity-100 focus-visible:opacity-100">
      <Pencil className="size-4" aria-hidden />
    </button>
  </div>;
  const props = {
    autoFocus: true, value: draft, maxLength, "aria-label": label, placeholder,
    onChange: (event: React.ChangeEvent<HTMLInputElement | HTMLTextAreaElement>) => setDraft(event.target.value),
    onBlur: () => void save(),
    onKeyDown: (event: React.KeyboardEvent) => {
      if (event.key === "Escape") { event.preventDefault(); event.stopPropagation(); setDraft(null); setError(""); }
      if (event.key === "Enter" && !(multiline && event.shiftKey)) { event.preventDefault(); void save(); }
    },
    className: `ui-field w-full rounded-control bg-elevated px-3 py-2 ${className ?? ""}`,
  };
  return <div className="w-full">
    {multiline ? <textarea rows={2} {...props} /> : <input {...props} />}
    {error && <p role="alert" className="mt-1 text-sm text-warn">{error}</p>}
  </div>;
}

export function PlaylistDetailView({ initial, sort = "", onSort }: {
  initial: PlaylistPage; /** How `initial` is ordered; empty for the playlist's own order. */ sort?: SongSort | ""; onSort: (sort: SongSort | "") => Promise<void>;
}) {
  const player = usePlayer();
  const { blocks } = useLikes();
  const { showToast } = useToast();
  const [error, setError] = useState("");
  const addSongs = useRef<HTMLInputElement>(null);
  const id = initial.id;
  const fetchPage = useCallback((page: number) => loadPlaylistPage(id, page, sort), [id, sort]);
  const pager = useInfinitePages(fetchPage, [initial], initial.rules === null ? onlyLike : undefined);
  const [searching, setSearching] = useState(false);
  const enhance = useEnhance(id, pager.pages.flatMap((page) => page.entries.map((entry) => entry.track)), (pager.pages[0] ?? initial).entryTotal, !pager.more);
  useLoadAllWhile(searching || enhance.on, pager);
  const first = pager.pages[0] ?? initial;
  const entries = pager.pages.flatMap((page) => page.entries);
  const data = { ...first, entries };

  const cover = coverUrls(first);
  // Mint picks the songs of a smart playlist, so only its details and rules can change.
  const smart = data.rules, owner = data.role === "owner", canEdit = canEditPlaylist(data), canAdd = canEdit && !smart;
  const [choosing, setChoosing] = useState(false);
  const menu = usePlaylistMenu(data);
  const change = async (body: Record<string, unknown>) => { setError(""); await changePlaylist(id, body); };
  const run = (body: Record<string, unknown>) => void change(body).catch((failure: unknown) => setError(errorMessage(failure)));
  const total = first.entryTotal;
  const duplicate = () => void musicRequest<{ id: string }>("collections", "POST", { title: `${data.title} (copy)`.slice(0, 200), sourceCollectionId: id })
    .then((copy) => navigate(playlistHref(copy.id))).catch((failure: unknown) => setError(errorMessage(failure)));
  const save = () => void musicRequest(`collections/${encodeURIComponent(id)}`, "PATCH", { action: "save" })
    .then(() => showToast("Saved to Your Library", "success"), (failure: unknown) => showToast(errorMessage(failure), "error"));
  const keptOut = allBlocked(blocks, data.entries.map((entry) => entry.track.id));
  const keepOut = () => void musicRequest(playlistBlockPath(id).replace("/api/music/", ""), keptOut ? "DELETE" : "PUT")
    .then(() => showToast(playlistBlockDone(!keptOut), "success"), (failure: unknown) => showToast(errorMessage(failure), "error"));
  // The page has its own buttons for these.
  const shown = ["Play", "Shuffle", ...(owner ? ["Rename", "Share"] : [])];
  const items = menu.items.filter((item) => !shown.includes(item.label));
  const moreItems: ActionMenuItem[] = [
    ...(canAdd ? [{ label: "Add songs", onSelect: () => { addSongs.current?.scrollIntoView({ block: "center" }); addSongs.current?.focus(); } }] : []),
    ...items.filter((item) => !item.danger),
    ...(smart ? [] : [{ label: "Duplicate", onSelect: duplicate }]),
    // A smart playlist has no songs of its own.
    ...(data.rules === null && data.entries.length ? [{ label: playlistBlockLabel(keptOut), onSelect: keepOut }] : []),
    ...items.filter((item) => item.danger),
  ];
  const more = useActionMenu(data.title, moreItems);
  const playable = data.entries.some((entry) => ["ready", "analyzing"].includes(entry.track.stage));
  const seconds = first.durationTotal;
  const members = (data.members ?? []).filter((member) => member.userId !== data.ownerId);
  const mixed = enhance.on && enhance.picks.length > 0;
  const rows = mixed ? mixEntries(data.entries.map((entry) => ({ key: entry.entryId, track: entry.track })), enhance.picks) : data.entries.map((entry) => ({ key: entry.entryId, track: entry.track }));
  /** Adds suggestions for good and moves each to where it was shown, so it visibly stays put instead of dropping to the end. */
  const keep = async (trackIds: string[]) => {
    const kept = new Set(trackIds), known = new Set(data.entries.map((entry) => entry.entryId));
    await addToPlaylist(id, trackIds);
    // Rows in another order say nothing about where a song belongs.
    if (!sort) try {
      const everything: PlaylistDetail["entries"] = [];
      for (let page = 0; ; page++) {
        const result = await loadPlaylistPage(id, page);
        everything.push(...result.entries);
        if (!result.hasMore) break;
      }
      const added = new Map<string, string[]>();
      for (const entry of everything) if (!known.has(entry.entryId) && kept.has(entry.track.id)) added.set(entry.track.id, [...(added.get(entry.track.id) ?? []), entry.entryId]);
      const live = new Set(everything.map((entry) => entry.entryId)), order: string[] = [];
      for (const row of rows) {
        if (!isEnhanced(row.key)) { if (live.has(row.key)) order.push(row.key); continue; }
        const entryId = added.get(row.track.id)?.shift();
        if (entryId) order.push(entryId);
      }
      const placed = new Set(order);
      for (const entry of everything) if (!placed.has(entry.entryId)) order.push(entry.entryId);
      if (order.some((entryId, index) => everything[index]?.entryId !== entryId)) await changePlaylist(id, { action: "reorder", entryIds: order });
    } catch { /* the songs are in the playlist; only their position is best effort */ }
    enhance.accepted(trackIds);
  };
  const collection = { kind: "playlist" as const, id, sort: sort || undefined };
  const play = (shuffle: boolean) => {
    if (!mixed) return player?.command({ action: "collection", collection, shuffle });
    const playable = rows.filter((row) => ["ready", "analyzing"].includes(row.track.stage)).map((row) => ({ ...trackPlayerItem(row.track), occurrenceId: row.key }));
    return player?.command({ action: "items", items: shuffle ? shuffled(playable) : playable });
  };

  return <section className="mx-auto max-w-6xl">
    <CollectionHeader artworkUrl={cover[0]} artwork={<PlaylistCover urls={cover} icon={<ListMusic className="size-16" />} eager className="size-full rounded-none" />}
      eyebrow={<p className="text-sm font-semibold text-muted"><Link href="/app/collection" className="hover:underline">{smart ? "Smart playlist" : "Playlist"}</Link></p>}
      title={<EditableText editable={owner} value={data.title} label="Playlist name" maxLength={200} className="text-3xl font-extrabold tracking-tight sm:text-5xl"
        onSave={(title) => change({ action: "update", title })}>
        <h1 className={playlistTitle}>{data.title}</h1>
      </EditableText>}
      description={(canEdit || data.description) && <EditableText editable={canEdit} value={data.description ?? ""} label="Description" placeholder="Add a description" multiline maxLength={1000}
        className="text-sm text-muted" onSave={(description) => change({ action: "update", description })}>
        <p className="text-sm leading-relaxed text-muted">{data.description || "Add a description"}</p>
      </EditableText>}
      metadata={<PlaylistByline name={data.saved === undefined ? data.ownerName ?? (owner ? "You" : "Owner") : <Link href={memberPath(data.ownerId)} className="rounded hover:underline focus-visible:outline-2 focus-visible:outline-mint">{data.ownerName}</Link>} songs={total} duration={seconds > 0 ? totalDuration(seconds) : null}
        avatars={<span className="flex -space-x-2">
          <Avatar userId={data.ownerId} name={data.ownerName ?? "?"} size="row" ring="ring-bg" />
          {members.slice(0, 3).map((member) => <Avatar key={member.userId} {...member} size="row" ring="ring-bg" />)}
        </span>}
        extra={!!members.length && <span>+ {members.length === 1 ? members[0]!.name : `${members.length} people`}</span>} />} />

    <PlaylistActions title={data.title} disabled={!player?.ready || player.busy || !playable} onPlay={() => play(false)} onShuffle={() => play(true)}>
      {smart ? canEdit && <button type="button" className={pillButton} onClick={() => setChoosing(true)}><SlidersHorizontal className="size-4" aria-hidden />Change songs</button>
        : <EnhanceButton on={enhance.on} busy={enhance.loading} onToggle={() => enhance.setOn(!enhance.on)} />}
      {owner && !smart && <button type="button" className={pillButton} onClick={menu.openPeople}><UserPlus className="size-4" aria-hidden />Share</button>}
      {data.saved === false && <button type="button" className={pillButton} onClick={save}><Plus className="size-4" aria-hidden />Save to Your Library</button>}
      {more.trigger({ className: "sm:opacity-100" })}
      {more.menu}
      {menu.dialogs}
      {choosing && smart && <SmartRulesDialog id={id} saved={smart} onClose={() => setChoosing(false)} />}
    </PlaylistActions>
    {error && <p role="alert" className="mb-4 text-sm text-warn">{error}</p>}
    {enhance.on && <EnhancePanel picks={enhance.picks.length} loading={enhance.loading} failed={enhance.failed} canEdit={canEdit}
      onRefresh={enhance.refresh} onOff={() => enhance.setOn(false)} onKeepAll={() => keep(enhance.picks.map((pick) => pick.track.id))} />}

    <PlaylistShelves id={data.id} />
    {data.entries.length ? <MusicTrackList hearts label={`Songs in ${data.title}`} searchLabel="Search in playlist" onSearching={setSearching} loadingMore={pager.more} collection={mixed ? undefined : collection} playAsQueue={mixed}
      toolbar={smart ? undefined : <SongSortSelect list={id} value={sort} choose={onSort} />}
      entries={rows} onReorder={!canEdit || mixed || sort ? undefined : (entryId, { neighbor, after }) => change({ action: "move", entryId, [after ? "after" : "before"]: neighbor })
        .catch((failure: unknown) => { setError(errorMessage(failure)); return false; })}
      rowClass={(key) => isEnhanced(key) ? "bg-mint/[.06] ring-1 ring-inset ring-mint/15" : undefined}
      actions={(key, track) => isEnhanced(key) ? <EnhancedRowActions title={track.title} canEdit={canEdit} onAdd={() => keep([track.id])} onDismiss={() => enhance.dismiss(track.id)} /> : null}
      menuOptions={(key, track) => isEnhanced(key) ? { extraActions: [
        ...(canEdit ? [{ label: "Add to this playlist", onSelect: () => void keep([track.id]).catch((failure: unknown) => setError(errorMessage(failure))) }] : []),
        { label: "Remove from Enhance", onSelect: () => enhance.dismiss(track.id) },
      ] } : !canAdd ? {} : { extraActions: [{ label: "Remove from this playlist", onSelect: () => run({ action: "remove", entryId: key }), danger: true }] }} />
      : <p className="py-4 text-muted">{smart ? "No songs match yet. New ones show up here by themselves." : <>This playlist is empty.{canEdit && " Search below to add songs."}</>}</p>}
    <PagesFooter more={pager.more} loading={pager.loading} error={pager.error} retry={pager.retry} sentinel={pager.sentinel} />

    {canAdd && <AddSongs onAdd={(trackIds) => addToPlaylist(id, trackIds)} existing={new Set(data.entries.map((entry) => entry.track.id))} inputRef={addSongs} />}
  </section>;
}

/** A playlist that is only a draft: nothing is saved until the first song is added. */
export function DraftPlaylist() {
  const [name, setName] = useState<string | null>(null);
  const [fallback, setFallback] = useState("My Playlist #1");
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => {
    let active = true;
    void listPlaylists().then((list) => { if (active) setFallback(nextPlaylistTitle(list.collections.map((playlist) => playlist.title))); }).catch(() => undefined);
    return () => { active = false; };
  }, []);
  const title = name?.trim() || fallback;
  const create = async (trackIds: string[]) => {
    const created = await createPlaylist(title);
    try { await addToPlaylist(created.id, trackIds); }
    catch (failure) { navigate(playlistHref(created.id), true); throw failure; }
    navigate(playlistHref(created.id), true);
  };
  return <section className="mx-auto max-w-6xl">
    <CollectionHeader artwork={<div className="grid size-full place-items-center bg-elevated text-muted" aria-hidden><ListMusic className="size-16" /></div>}
      eyebrow={<p className="text-sm font-semibold text-muted">Playlist · Draft</p>}
      title={<label className="flex items-center gap-2 rounded-control border border-dashed border-transparent hover:border-line focus-within:border-mint">
        <span className="sr-only">Playlist name</span>
        <input value={name ?? fallback} maxLength={200} onChange={(event) => setName(event.target.value)} onFocus={(event) => event.currentTarget.select()}
          onBlur={() => { if (!name?.trim()) setName(null); }}
          className="min-w-0 flex-1 truncate bg-transparent text-3xl font-extrabold tracking-tight text-fg outline-none sm:text-5xl" />
        <Pencil className="mr-2 size-5 shrink-0 text-muted" aria-hidden />
      </label>}
      metadata={<><span className="font-semibold text-fg">You</span> · Add a song to save it</>} />
    <SmartStarts onPick={async (preset) => navigate(playlistHref((await createPlaylist(name?.trim() || preset.title, undefined, preset.rules)).id), true)} />
    <AddSongs onAdd={create} existing={new Set()} inputRef={input} heading="Let’s find something for your playlist" autoFocus />
  </section>;
}

type Candidate = { key: string; title: string; artist: string; artworkUrl: string | null; durationSec: number | null; explicit?: boolean; play: () => void; add: () => Promise<string> };

/** One search box over your library and the catalog; each result is heard from its cover and added with one click. */
export function AddSongs({ onAdd, existing, inputRef, heading = "Let’s find something for your playlist", autoFocus, initialQuery = "" }: {
  /** Empty inside a dialog, which has its own title. */
  heading?: string; autoFocus?: boolean; initialQuery?: string; onAdd: (trackIds: string[]) => Promise<unknown>; existing: Set<string>; inputRef?: React.RefObject<HTMLInputElement | null>;
}) {
  const store = useImportStore();
  const player = usePlayer();
  const command = player?.command;
  const [query, setQuery] = useState(initialQuery);
  const [results, setResults] = useState<{ query: string; items: Candidate[]; error: string } | null>(null);
  const [added, setAdded] = useState<Record<string, "adding" | "added" | string>>({});
  const trimmed = query.trim().replace(/\s+/gu, " ");

  useEffect(() => {
    if (trimmed.length < 2) return;
    const controller = new AbortController();
    const timer = window.setTimeout(() => {
      void Promise.allSettled([
        musicRequest<{ tracks: TrackView[] }>(`library?${new URLSearchParams({ q: trimmed })}`),
        store ? findSongs(trimmed, controller.signal) : [],
      ]).then(([library, catalog]) => {
        if (controller.signal.aborted) return;
        const local: Candidate[] = library.status === "fulfilled" ? library.value.tracks.slice(0, 8).map((track) => ({
          key: `track:${track.id}`, title: track.title, artist: track.artist, artworkUrl: track.artworkUrl ?? null,
          durationSec: track.durationSec ?? null, explicit: track.explicit, play: () => void command?.({ action: "items", items: [trackPlayerItem(track)] }), add: async () => track.id,
        })) : [];
        const seen = new Set(local.map((item) => `${item.title}\u0000${item.artist}`.toLowerCase()));
        const remote: Candidate[] = catalog.status === "fulfilled" && store ? catalog.value.flatMap((song) => {
          if (seen.has(`${song.title}\u0000${song.artist}`.toLowerCase())) return [];
          return [{ key: `yt:${song.videoId}`, title: song.title, artist: song.artist ?? "", artworkUrl: song.thumbnail_url ?? null,
            durationSec: song.duration_seconds ?? null, explicit: song.explicit, play: () => store.play([song], 0, { query: trimmed }), add: () => store.ensureTrack(song, { query: trimmed }) }];
        }) : [];
        const failed = library.status === "rejected" && (catalog.status === "rejected" || !store);
        setResults({ query: trimmed, items: [...local, ...remote], error: failed ? "Search isn’t available right now. Try again." : "" });
      });
    }, 300);
    return () => { window.clearTimeout(timer); controller.abort(); };
  }, [trimmed, store, command]);

  const add = async (item: Candidate) => {
    setAdded((state) => ({ ...state, [item.key]: "adding" }));
    try {
      const trackId = await item.add();
      await onAdd([trackId]);
      setAdded((state) => ({ ...state, [item.key]: "added" }));
    } catch (failure) {
      setAdded((state) => ({ ...state, [item.key]: errorMessage(failure) }));
    }
  };
  const shown = trimmed.length >= 2 && results?.query === trimmed ? results : null;

  return <section aria-label={heading ? undefined : "Find a song"} aria-labelledby={heading ? "add-songs-heading" : undefined} className={heading ? "mt-10 border-t border-line pt-6" : undefined}>
    {heading && <h2 id="add-songs-heading" className="text-xl font-bold">{heading}</h2>}
    <label className="relative mt-4 block max-w-md">
      <span className="sr-only">Search for songs to add</span>
      <Search className="pointer-events-none absolute left-3 top-1/2 size-4 -translate-y-1/2 text-muted" aria-hidden />
      <input ref={inputRef} autoFocus={autoFocus} type="search" value={query} maxLength={200} onChange={(event) => setQuery(event.target.value)}
        placeholder="Search for songs" autoComplete="off" className="ui-field min-h-11 w-full rounded-control bg-elevated pl-9 pr-4" />
    </label>
    <div aria-live="polite" className="mt-3">
      {trimmed.length >= 2 && !shown && <p role="status" className="text-sm text-muted">Searching…</p>}
      {shown?.error && <p role="alert" className="text-sm text-warn">{shown.error}</p>}
      {shown && !shown.error && !shown.items.length && <p className="text-sm text-muted">No songs match “{trimmed}”.</p>}
      {!!shown?.items.length && <ul aria-label="Songs you can add" className="grid gap-1">
        {shown.items.map((item) => {
          const state = added[item.key] ?? (item.key.startsWith("track:") && existing.has(item.key.slice(6)) ? "in" : "");
          const failed = state && !["adding", "added", "in"].includes(state);
          return <li key={item.key} className="flex min-h-14 items-center gap-3 rounded-md px-2 hover:bg-hover">
            <button type="button" aria-label={`Play ${item.title}`} disabled={!player?.ready} onClick={item.play}
              className="group relative size-10 shrink-0 overflow-hidden rounded focus-visible:outline-2 focus-visible:outline-mint">
              <Artwork track={{ artworkUrl: item.artworkUrl ?? "" }} className="size-10 rounded" />
              <span className="absolute inset-0 grid place-items-center bg-bg/50 opacity-0 transition-opacity group-hover:opacity-100 group-focus-visible:opacity-100 [@media(hover:none)]:opacity-100"><Play className="size-4 fill-current text-fg" aria-hidden /></span>
            </button>
            <div className="min-w-0 flex-1">
              <p className="truncate font-semibold">{item.title}</p>
              <p className="truncate text-sm text-muted">{item.explicit && <ExplicitMark />}{item.artist}{failed && <span role="alert" className="ml-2 text-warn">{state}</span>}</p>
            </div>
            {item.durationSec ? <span className="hidden text-sm text-muted sm:inline">{formatDuration(item.durationSec)}</span> : null}
            <button type="button" disabled={state === "adding"} onClick={() => void add(item)}
              aria-label={state === "added" ? `Add ${item.title} again` : `Add ${item.title} to playlist`} className={pillButton}>
              {state === "adding" ? "Adding…" : state === "added" ? <><Check className="size-4 text-mint" aria-hidden />Added</>
                : <><Plus className="size-4" aria-hidden />{state === "in" ? "Add again" : "Add"}</>}
            </button>
          </li>;
        })}
      </ul>}
    </div>
  </section>;
}
