import { useEffect, useState, type ReactNode } from "react";
import { Check, Link2, Share2, X } from "lucide-react";
import {
  accessChoices, linkAccess, memberAccess, playlistJoinPath, type LinkAccess, type PlaylistRole, type PlaylistShare,
} from "@mint/client/playlists";
import { playlistMenu, removeQuestion, SAVED, type PlaylistAct } from "@mint/client/playlist-menu";
import { showDone } from "@mint/client/profiles";
import type { ActionMenuItem } from "@/components/app/action-menu";
import { usePlayer } from "@/components/app/player";
import { openPlaylistPicker } from "@/components/app/playlist-picker";
import { playlistTrackIds } from "@/components/app/playlists";
import { songSort, songSorts } from "@mint/client/library";
import type { SongSort } from "@mint/client/playback";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { Dialog } from "@/components/ui/interactive";
import { useToast } from "@/components/ui/toast";
import { lastMusic, musicRequest, type CollectionDetail, type CollectionList } from "@/lib/music-client";
import { openingItems } from "./features/actions";
import { useFeatures } from "./features/api";
import { navigate } from "./navigation";
import { Avatar, PersonSearch } from "./people";
import type { PlayerCollection } from "@/lib/player-protocol";
import { useJamBadge } from "@/lib/jam-bridge";
import { useCopy } from "./use-copy";

/** The Rust API adds the owner's name and accepted members to every playlist detail. */
export type PlaylistDetail = CollectionDetail & { ownerName?: string; members?: { userId: string; name: string; canEdit?: boolean }[] };
/** One 100-entry page of a playlist; `entryTotal` and `durationTotal` cover the whole playlist. */
export type PlaylistPage = PlaylistDetail & { hasMore: boolean; entryTotal: number; durationTotal: number };
export type PlaylistRef = { id: string; title: string; description?: string; role: PlaylistRole; rules: unknown; /** Its own picture, if it has one. */ artworkUrl?: string | null; /** On its owner's page. */ onProfile?: boolean; /** False when it was only opened from there. */ saved?: boolean; /** Known only in the library lists. */ pinned?: boolean; folderId?: string | null };

export const pillButton = "inline-flex min-h-11 items-center justify-center gap-2 rounded-full bg-elevated px-4 py-2 text-sm font-semibold hover:bg-hover focus-visible:outline-2 focus-visible:outline-mint disabled:opacity-40";
export const primaryButton = "inline-flex min-h-11 items-center justify-center rounded-full bg-mint px-5 text-sm font-bold text-mint-ink hover:bg-mint-strong focus-visible:outline-2 focus-visible:outline-mint disabled:opacity-40";

export function errorMessage(error: unknown) {
  return error instanceof Error ? error.message : "Your music could not load. Try again.";
}

export const playlistHref = (id: string) => `/app/collection/${encodeURIComponent(id)}`;

const pagePath = (id: string, page: number, sort: SongSort | "") => `collections/${encodeURIComponent(id)}?page=${page}${sort && `&sort=${sort}`}`;
export function loadPlaylistPage(id: string, page: number, sort: SongSort | "" = "") {
  return musicRequest<PlaylistPage>(pagePath(id, page, sort));
}
/** The start of a playlist as it was the last time. */
export const lastPlaylistPage = (id: string, sort: SongSort | "") => lastMusic<PlaylistPage>(pagePath(id, 0, sort));

const sortKey = (list: string) => `mint:sort:${list}`;
/** The order last chosen here for a playlist, or for "likes". */
export function savedSort(list: string): SongSort | "" {
  try { return songSort(list === "likes", localStorage.getItem(sortKey(list))); } catch { return ""; }
}

/** Puts a list in another order. `choose` loads and shows it, so the songs stay on screen until then. */
export function SongSortSelect({ list, value, choose }: { /** A playlist, or "likes". */ list: string; value: SongSort | ""; choose: (sort: SongSort | "") => Promise<void> }) {
  const { showToast } = useToast();
  const [pending, setPending] = useState<SongSort | "" | null>(null);
  const change = async (sort: SongSort | "") => {
    setPending(sort);
    try {
      await choose(sort);
      try { localStorage.setItem(sortKey(list), sort); } catch { /* the choice just isn't remembered */ }
    } catch (failure) { showToast(errorMessage(failure), "error"); }
    finally { setPending(null); }
  };
  return <select aria-label="Sort songs" value={pending ?? value} disabled={pending !== null} onChange={(event) => void change(event.target.value as SongSort | "")}
    className="h-11 rounded-full bg-elevated px-3 text-sm focus-visible:outline-2 focus-visible:outline-mint">
    {songSorts(list === "likes").map(({ value, label }) => <option key={value} value={value}>{label}</option>)}
  </select>;
}

/** Sends a revisioned change using the latest revision, retrying once when another session changed it in between. */
export async function changePlaylist(id: string, change: Record<string, unknown>) {
  for (let attempt = 0; ; attempt++) {
    const { revision } = await loadPlaylistPage(id, 0);
    try {
      return await musicRequest<{ id: string }>(`collections/${encodeURIComponent(id)}`, "PATCH", { ...change, revision });
    } catch (error) {
      if (attempt >= 1 || !(error instanceof Error) || !/changed in another session/i.test(error.message)) throw error;
    }
  }
}

/** What pages of plugins can do with a list, such as a DJ mix of it. The list itself stays as it is. */
export function useOpenings() {
  const player = usePlayer(), jam = useJamBadge(), features = useFeatures();
  return (title: string, id?: string): (ActionMenuItem & { key: string })[] => jam.active ? [] : openingItems(features, "playlist", id ? { kind: "playlist", id, title } : { kind: "liked", title }).map((item) => ({ ...item, disabled: !player?.ready }));
}

/** The page of a playlist has Play and Shuffle of its own, and can do more with its songs. */
export type PlaylistPageActs = { can: Partial<Record<PlaylistAct, () => void>>; enhanced: boolean; keptOut: boolean; /** Nothing is in it yet. */ empty: boolean };

/** The menu of a playlist, the same on its page, its tile and its sidebar link. */
export function usePlaylistMenu(playlist: PlaylistRef | null, { onDeleted, page }: { onDeleted?: () => void; page?: PlaylistPageActs } = {}) {
  const player = usePlayer();
  const openings = useOpenings();
  const { showToast } = useToast();
  const [dialog, setDialog] = useState<"edit" | "folder" | "people" | "delete" | "leave" | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const close = () => { setDialog(null); setError(""); };
  const path = `collections/${encodeURIComponent(playlist?.id ?? "")}`;
  const play = (shuffle: boolean) => playlist && player?.command({ action: "collection", collection: { kind: "playlist", id: playlist.id }, shuffle });
  const organize = (change: { pinned?: boolean; folderId?: string | null }) => musicRequest(`${path}/organization`, "PATCH",
    { pinned: !!playlist!.pinned, folderId: playlist!.folderId ?? null, ...change });
  /** Says what went wrong, or what was done. */
  const run = (action: Promise<unknown>, done?: string) => void action.then(() => { if (done) showToast(done, "success"); }, (failure: unknown) => showToast(errorMessage(failure), "error"));
  const can: Partial<Record<PlaylistAct, () => void>> = !playlist ? {} : {
    ...(page ? {} : { play: () => void play(false), shuffle: () => void play(true) }),
    save: () => run(musicRequest(path, "PATCH", { action: "save" }), SAVED),
    addTo: () => openPlaylistPicker({ title: playlist.title, from: playlist.id, trackIds: async () => [...await playlistTrackIds(playlist.id)] }),
    edit: () => setDialog("edit"),
    covers: () => run(changePlaylist(playlist.id, { action: "update", artworkUrl: null })),
    ...(playlist.role === "owner" ? { share: () => setDialog("people") } : {}),
    visibility: () => run(musicRequest(path, "PATCH", { action: "profile", shown: !playlist.onProfile }), showDone(!playlist.onProfile)),
    pin: () => run(organize({ pinned: !playlist.pinned })),
    folder: () => setDialog("folder"),
    copy: () => run(musicRequest<{ id: string }>("collections", "POST", { title: `${playlist.title.slice(0, 193)} (copy)`, sourceCollectionId: playlist.id }).then((copy) => navigate(playlistHref(copy.id)))),
    leave: () => setDialog("leave"), delete: () => setDialog("delete"),
    ...page?.can,
  };
  const items: ActionMenuItem[] = !playlist ? [] : playlistMenu({ ...playlist, enhanced: page?.enhanced, keptOut: page?.keptOut }, can, page?.empty ? [] : openings(playlist.title, playlist.id))
    .map(({ act, label, danger, opening }) => opening ?? { label, onSelect: can[act]!, danger, disabled: (act === "play" || act === "shuffle") && !player?.ready });
  const finish = async (action: () => Promise<unknown>) => {
    setBusy(true); setError("");
    try { await action(); close(); return true; } catch (failure) { setError(errorMessage(failure)); return false; } finally { setBusy(false); }
  };
  const removed = () => { onDeleted?.(); if (location.pathname === playlistHref(playlist!.id)) navigate("/app/collection"); };
  const dialogs: ReactNode = playlist && <>
    {dialog === "folder" && <FolderDialog title={playlist.title} current={playlist.folderId ?? null} busy={busy} error={error} onClose={close}
      onMove={(folderId) => void finish(async () => organize({ folderId: await folderId() }))} />}
    {dialog === "edit" && <RenameDialog heading="Edit details" title={playlist.title} description={playlist.description ?? ""} busy={busy} error={error} onClose={close}
      onSave={(title, description) => void finish(() => changePlaylist(playlist.id, { action: "update", title, description }))} />}
    {dialog === "people" && <AddPeopleDialog playlistId={playlist.id} title={playlist.title} onClose={close} />}
    {(["delete", "leave"] as const).map((way) => { const { title, text, action } = removeQuestion(playlist.title, way === "delete"); return <ConfirmDialog key={way} open={dialog === way} onOpenChange={(open) => { if (!open) close(); }} busy={busy}
      title={title} confirmLabel={action} description={<>{text}{error && <span role="alert" className="mt-2 block text-warn">{error}</span>}</>}
      onConfirm={() => finish(() => way === "delete" ? changePlaylist(playlist.id, { action: "delete" }) : musicRequest(path, "PATCH", { action: "leave" })).then((ok) => { if (ok) removed(); })} />; })}
  </>;
  return { items, dialogs, edit: () => setDialog("edit") };
}

export function RenameDialog({ heading, title, description, maxLength = 200, busy, error, onClose, onSave }: {
  heading: string; title: string; /** Only for what has one. */ description?: string; maxLength?: number; busy: boolean; error: string; onClose: () => void; onSave: (title: string, description: string) => void;
}) {
  const [value, setValue] = useState(title), [about, setAbout] = useState(description ?? "");
  return <Dialog open onOpenChange={(open) => { if (!open) onClose(); }} title={heading}>
    <form className="grid gap-4" onSubmit={(event) => { event.preventDefault(); if (value.trim() && !busy) onSave(value.trim(), about.trim()); }}>
      <label className="grid gap-2 text-sm font-semibold">Name
        <input autoFocus required maxLength={maxLength} value={value} onChange={(event) => setValue(event.target.value)}
          className="ui-field min-h-11 rounded-control bg-elevated px-4 font-normal" />
      </label>
      {description !== undefined && <label className="grid gap-2 text-sm font-semibold">Description
        <textarea rows={3} maxLength={1000} value={about} onChange={(event) => setAbout(event.target.value)} className="ui-field rounded-control bg-elevated px-4 py-2 font-normal" />
      </label>}
      {error && <p role="alert" className="text-sm text-warn">{error}</p>}
      <div className="flex justify-end gap-2">
        <button type="button" className={pillButton} onClick={onClose}>Cancel</button>
        <button type="submit" className={primaryButton} disabled={busy || !value.trim()}>{busy ? "Saving…" : "Save"}</button>
      </div>
    </form>
  </Dialog>;
}

/** Picks a folder for a playlist, or makes one. */
function FolderDialog({ title, current, busy, error, onClose, onMove }: {
  title: string; current: string | null; busy: boolean; error: string; onClose: () => void; onMove: (folderId: () => Promise<string | null>) => void;
}) {
  const [folders, setFolders] = useState<CollectionList["folders"] | null>(null);
  const [failed, setFailed] = useState("");
  const [name, setName] = useState("");
  useEffect(() => {
    let active = true;
    void musicRequest<CollectionList>("collections").then((list) => { if (active) setFolders(list.folders); })
      .catch((failure: unknown) => { if (active) setFailed(errorMessage(failure)); });
    return () => { active = false; };
  }, []);
  return <Dialog open onOpenChange={(open) => { if (!open) onClose(); }} title={`Move ${title}`}>
    <div className="grid gap-4">
      {folders ? <ul aria-label="Folders" className="grid max-h-72 gap-1 overflow-y-auto">
        {[{ id: null, title: "No folder" }, ...folders].map((folder) => <li key={folder.id ?? "none"}>
          <button type="button" disabled={busy} aria-pressed={folder.id === current} onClick={() => folder.id === current ? onClose() : onMove(async () => folder.id)}
            className="flex min-h-11 w-full items-center gap-3 rounded-md px-3 text-left hover:bg-hover focus-visible:outline-2 focus-visible:outline-mint disabled:opacity-40">
            <span className="min-w-0 flex-1 truncate font-semibold">{folder.title}</span>{folder.id === current && <Check className="size-4 text-mint" aria-hidden />}
          </button></li>)}
      </ul> : !failed && <p role="status" className="text-sm text-muted">Loading…</p>}
      <form className="flex gap-2" onSubmit={(event) => {
        event.preventDefault();
        if (name.trim() && !busy) onMove(async () => (await musicRequest<{ id: string }>("folders", "POST", { title: name.trim() })).id);
      }}>
        <input aria-label="New folder name" placeholder="New folder" maxLength={100} value={name} onChange={(event) => setName(event.target.value)}
          className="ui-field min-h-11 min-w-0 flex-1 rounded-control bg-elevated px-4" />
        <button type="submit" className={primaryButton} disabled={busy || !name.trim()}>Create</button>
      </form>
      {(error || failed) && <p role="alert" className="text-sm text-warn">{error || failed}</p>}
    </div>
  </Dialog>;
}

/** Turns a playlist's link on or off, says what it allows and hands it out. */
function ShareLink({ share, title, busy, choose }: { share: PlaylistShare; title: string; busy: boolean; choose: (access: LinkAccess) => void }) {
  const { copied, copy } = useCopy();
  const access = linkAccess(share), link = share && `${window.location.origin}${playlistJoinPath(share.code)}`;
  return <section aria-labelledby="share-link-heading" className="border-t border-line pt-4">
    <h3 id="share-link-heading" className="mb-2 text-sm font-bold">Share with a link</h3>
    <div role="group" aria-label="What the link allows" className="grid grid-cols-3 gap-1 rounded-full bg-elevated p-1">
      {accessChoices.map(({ id, label }) => <button key={id} type="button" disabled={busy} aria-pressed={access === id} onClick={() => { if (access !== id) choose(id); }}
        className={`min-h-11 rounded-full text-sm font-semibold focus-visible:outline-2 focus-visible:outline-mint disabled:opacity-60 ${access === id ? "bg-mint text-mint-ink" : "text-muted hover:text-fg"}`}>{label}</button>)}
    </div>
    <p className="mt-2 text-xs text-muted">{accessChoices.find((choice) => choice.id === access)!.hint}</p>
    {link && <div className="mt-3 flex flex-wrap gap-2">
      <input readOnly value={link} aria-label="Playlist link" onFocus={(event) => event.currentTarget.select()}
        className="ui-field min-h-11 min-w-0 flex-1 basis-48 rounded-control bg-elevated px-3 text-sm" />
      <button type="button" className={pillButton} onClick={() => void copy(link)}>{copied ? <Check className="size-4 text-mint" aria-hidden /> : <Link2 className="size-4" aria-hidden />}Copy link</button>
      {typeof navigator.share === "function" && <button type="button" className={pillButton} aria-label="Send link"
        onClick={() => void navigator.share({ title, url: link }).catch(() => undefined)}><Share2 className="size-4" aria-hidden /></button>}
    </div>}
  </section>;
}

/** Search Mint members by name (or exact email) and add them as collaborators; owners can remove people too. */
export function AddPeopleDialog({ playlistId, title, onClose }: { playlistId: string; title: string; onClose: () => void }) {
  const [detail, setDetail] = useState<PlaylistDetail | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");

  useEffect(() => {
    let active = true;
    const load = () => void loadPlaylistPage(playlistId, 0).then((data) => { if (active) setDetail(data); })
      .catch((failure: unknown) => { if (active) setError(errorMessage(failure)); });
    load();
    window.addEventListener("mint:music-changed", load);
    return () => { active = false; window.removeEventListener("mint:music-changed", load); };
  }, [playlistId]);

  const people = detail?.collaborators ?? [];
  const known = new Set(people.map((person) => person.userId));
  const act = async (key: string, change: Record<string, unknown>, done: string) => {
    setBusy(key); setError(""); setNotice("");
    try { await changePlaylist(playlistId, change); setNotice(done); }
    catch (failure) { setError(errorMessage(failure)); }
    finally { setBusy(null); }
  };

  return <Dialog open onOpenChange={(open) => { if (!open) onClose(); }} title={`Share ${title}`}>
    <div className="grid gap-4">
      <PersonSearch busy={busy} done={(person) => known.has(person.userId) ? "Added" : null}
        pick={({ userId, name }) => void act(userId, { action: "invite", userId }, `Invited ${name}. They’ll see the playlist once they accept.`)} />
      {notice && <p role="status" className="text-sm text-mint">{notice}</p>}
      {error && <p role="alert" className="text-sm text-warn">{error}</p>}
      {detail?.share !== undefined && <ShareLink share={detail.share} title={title} busy={!!busy}
        choose={(access) => void act("link", { action: "share", access }, access === "off" ? "The old link no longer works." : "")} />}
      <section aria-label="People on this playlist" className="border-t border-line pt-4">
        <h3 className="mb-2 text-sm font-bold">Who’s on this playlist</h3>
        {!detail ? <p role="status" className="text-sm text-muted">Loading…</p> : <ul className="grid gap-1">
          <li className="flex min-h-11 items-center gap-3 px-2">
            <Avatar userId={detail.ownerId} name={detail.ownerName ?? "You"} size="row" />
            <span className="min-w-0 flex-1 truncate font-semibold">{detail.ownerName ?? "You"}</span>
            <span className="text-xs text-muted">Owner</span>
          </li>
          {people.map((person) => <li key={person.userId} className="flex min-h-11 items-center gap-3 rounded-md px-2 hover:bg-hover">
            <Avatar {...person} size="row" />
            <span className="min-w-0 flex-1 truncate">{person.name}</span>
            {person.canEdit === undefined || !person.accepted ? <span className="text-xs text-muted">{memberAccess(person)}</span>
              : <select aria-label={`What ${person.name} can do`} disabled={!!busy} value={person.canEdit ? "edit" : "listen"}
                onChange={(event) => void act(person.userId, { action: "role", userId: person.userId, access: event.target.value }, "")}
                className="ui-field min-h-11 rounded-control bg-elevated px-2 text-sm disabled:opacity-40">
                <option value="listen">Can listen</option><option value="edit">Can edit</option>
              </select>}
            <button type="button" disabled={!!busy} aria-label={`Remove ${person.name}`}
              className="grid size-11 place-items-center rounded-full text-muted hover:bg-hover hover:text-fg focus-visible:outline-2 focus-visible:outline-mint disabled:opacity-40"
              onClick={() => void act(person.userId, { action: "revoke", userId: person.userId }, `Removed ${person.name}.`)}>
              <X className="size-4" aria-hidden />
            </button>
          </li>)}
        </ul>}
      </section>
      <div className="flex justify-end"><button type="button" className={primaryButton} onClick={onClose}>Done</button></div>
    </div>
  </Dialog>;
}
