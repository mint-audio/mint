import { useCallback, useEffect, useMemo, useState } from "react";
import { Blend, Check, Copy, Play, RefreshCw, Share2, Sparkles, UserPlus } from "lucide-react";
import { Artwork } from "@/components/artwork";
import { useActionMenu } from "@/components/app/action-menu";
import { CollectionHeader, PlaylistActions, PlaylistTrackList, PlaylistTrackRow } from "@/components/app/music-track-list";
import { TrackMenuButton, usePlayer } from "@/components/app/player";
import { LikeButton } from "@/components/app/like-button";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { Dialog } from "@/components/ui/interactive";
import { Button } from "@/components/ui/primitives";
import { Skeleton } from "@/components/ui/primitives";
import { useToast } from "@/components/ui/toast";
import { shuffled } from "@/lib/browser-catalog";
import { formatDuration } from "@/lib/format";
import { trackPlayerItem } from "@/lib/player-protocol";
import { ArtistLink } from "@/components/app/music-links";
import { BlendError, getBlend, joinBlend, leaveBlend, previewBlend, refreshBlend, renameBlend, rotateBlendCode } from "./blend-api";
import {
  attributedMembers, attributionLabel, blendFull, blendInviteLink, blendPath, blendTimeMs, filterTracks, memberNames, normalizeBlendCode, refreshNote,
  type BlendFilter, type BlendPreview, type BlendTrack, type BlendView,
} from "./blend-state";
import { BlendAvatars, BlendCover, MatchRing, useCreateBlend } from "./blend-ui";
import { JamQr } from "./jam-qr";
import { useCopy } from "./use-copy";
import { BackButton } from "./catalog-pages";
import Link from "./link";
import { Avatar, InviteByName } from "./people";
import { navigate } from "./navigation";
import { RenameDialog } from "./playlist-actions";

const focus = "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-mint";
const message = (failure: unknown, fallback: string) => failure instanceof BlendError ? failure.message : fallback;

/** The invite landing page: /app/blend/<code>. */
export function BlendJoinPage({ code: raw }: { code: string }) {
  const code = normalizeBlendCode(raw);
  const { showToast } = useToast();
  const [preview, setPreview] = useState<BlendPreview | null>(null);
  const [state, setState] = useState<"loading" | "ready" | "invalid">("loading");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  useEffect(() => {
    const controller = new AbortController();
    void previewBlend(code, controller.signal)
      .then((value) => { setPreview(value); setState("ready"); })
      .catch((failure: unknown) => { if (!controller.signal.aborted) { setError(message(failure, "That invite couldn’t be checked.")); setState("invalid"); } });
    return () => controller.abort();
  }, [code]);
  const join = async () => {
    setBusy(true); setError("");
    try { const blend = await joinBlend(code); showToast("You’re in the Blend", "success"); navigate(blendPath(blend.id), true); }
    catch (failure) { setError(message(failure, "That Blend couldn’t be joined. Try again.")); }
    finally { setBusy(false); }
  };
  const full = !!preview && blendFull(preview);
  return <div className="mx-auto flex max-w-md flex-col items-center px-2 py-10 text-center sm:py-16">
    <h1 className="sr-only">Join a Blend</h1>
    {state === "loading" ? <div role="status" aria-label="Checking your invite" className="grid w-full place-items-center gap-4">
      <Skeleton className="size-28 rounded-3xl" /><Skeleton className="h-5 w-48 rounded" /><Skeleton className="h-4 w-64 rounded" />
    </div> : state === "invalid" || !preview ? <>
      <BlendCover members={[]} className="size-28 rounded-3xl" />
      <p className="mt-6 text-2xl font-bold tracking-tight">This invite doesn’t work</p>
      <p role="alert" className="mt-2 text-sm text-muted">{error || "The link may have changed or the Blend is full."}</p>
    </> : <>
      <BlendCover members={[preview.creator]} className="size-28 rounded-3xl shadow-raised" />
      <p className="mt-6 text-sm font-semibold uppercase tracking-wide text-mint">Blend invite</p>
      <p className="mt-2 text-3xl font-bold tracking-tight">{preview.creator.name} invited you to a Blend</p>
      <p className="mt-3 max-w-xs text-sm text-muted">A playlist made from both your tastes. You’ll see your match, shared artists and who each song came from.
        {preview.memberCount > 1 && ` ${preview.memberCount} people are in it.`}</p>
      {full ? <p role="status" className="mt-8 text-muted">This Blend is full.</p>
        : <Button className="mt-8 min-w-40" size="lg" loading={busy} onClick={() => void join()}>Join Blend</Button>}
      {error && <p role="alert" className="mt-4 text-sm text-danger">{error}</p>}
    </>}
    <Link href="/app/collection" className={`mt-8 inline-flex min-h-11 items-center rounded-full px-3 text-sm text-muted hover:text-fg ${focus}`}>Not now</Link>
  </div>;
}

/** Link, QR, copy and native share for a Blend's invite. */
function InviteCard({ view, onChange }: { view: BlendView; onChange: (view: BlendView) => void }) {
  const { showToast } = useToast();
  const { copied, copy } = useCopy();
  const [rotating, setRotating] = useState(false);
  const link = blendInviteLink(window.location.origin, view.code);
  const canShare = typeof navigator.share === "function";
  const rotate = async () => {
    setRotating(true);
    try { onChange(await rotateBlendCode(view.id)); showToast("New invite link ready. The old one stops working.", "success"); }
    catch (failure) { showToast(message(failure, "A new invite link couldn’t be made."), "error"); }
    finally { setRotating(false); }
  };
  return <><section aria-label="Invite link" className="flex flex-col items-center gap-5 rounded-surface bg-surface p-5 sm:flex-row">
    <JamQr text={link} label="QR code that opens your Blend invite" className="size-36 shrink-0 rounded-lg" />
    <div className="w-full min-w-0 text-center sm:text-left">
      <p className="text-xs font-semibold uppercase tracking-wide text-muted">Invite link</p>
      <input readOnly value={link} aria-label="Blend invite link" onFocus={(event) => event.currentTarget.select()}
        className={`mt-1 min-h-11 w-full rounded-control bg-elevated px-3 font-mono text-sm text-fg ${focus}`} />
      <div className="mt-3 flex flex-wrap justify-center gap-2 sm:justify-start">
        <Button type="button" size="sm" onClick={() => void copy(link)}>
          {copied ? <Check className="size-4" aria-hidden /> : <Copy className="size-4" aria-hidden />}Copy link
        </Button>
        {canShare && <Button type="button" variant="secondary" size="sm"
          onClick={() => void navigator.share({ title: "Join my Blend on Mint", text: "Let’s make a playlist from both our tastes", url: link }).catch(() => undefined)}>
          <Share2 className="size-4" aria-hidden />Share
        </Button>}
        {view.isCreator && <Button type="button" variant="quiet" size="sm" loading={rotating} onClick={() => void rotate()}>
          <RefreshCw className="size-4" aria-hidden />New link
        </Button>}
      </div>
      <p className="mt-3 text-xs text-muted">Anyone with this link who has a Mint account can join, up to 10 people. Send it anywhere.</p>
    </div>
  </section>
  <InviteByName kind="blend" id={view.id} inside={view.members} /></>;
}

function PendingBlend({ view, onChange }: { view: BlendView; onChange: (view: BlendView) => void }) {
  return <section className="mx-auto max-w-2xl py-6 text-center" aria-labelledby="blend-invite-title">
    <BlendCover members={view.members} className="mx-auto size-32 rounded-3xl shadow-raised" />
    <p className="mt-6 text-sm font-semibold uppercase tracking-wide text-mint">Blend</p>
    <h1 id="blend-invite-title" className="mt-1 text-3xl font-extrabold tracking-tight sm:text-4xl">Invite a friend</h1>
    <p className="mx-auto mt-2 max-w-md text-sm text-muted">Share this link. When someone joins, Mint blends your listening into one playlist and shows how well your tastes match.</p>
    <div className="mt-8 text-left"><InviteCard view={view} onChange={onChange} /></div>
    <p role="status" className="mt-6 flex items-center justify-center gap-2 text-sm text-muted">
      <span aria-hidden className="size-2 rounded-full bg-mint motion-safe:animate-pulse" />Waiting for someone to join…
    </p>
    <Link href="/app/collection" className={`mt-4 inline-flex min-h-11 items-center rounded-full px-3 text-sm text-muted hover:text-fg ${focus}`}>Back to your library</Link>
  </section>;
}

function Chip({ active, onClick, children }: { active: boolean; onClick: () => void; children: React.ReactNode }) {
  return <button type="button" aria-pressed={active} onClick={onClick}
    className={`min-h-10 rounded-full px-4 text-sm font-semibold transition-colors motion-reduce:transition-none ${active ? "bg-fg text-bg" : "bg-elevated hover:bg-hover"} ${focus}`}>{children}</button>;
}

function Attribution({ track, view, selfId }: { track: BlendTrack; view: BlendView; selfId: string }) {
  const label = attributionLabel(track, view.members, selfId);
  const who = attributedMembers(track, view.members);
  return <span role="img" aria-label={label} title={label} className="inline-flex shrink-0 items-center">
    {track.source === "discovery"
      ? <span className="inline-grid size-6 place-items-center rounded-full bg-mint/15 text-mint"><Sparkles className="size-3.5" aria-hidden /></span>
      : <BlendAvatars members={who} size="sm" ring="ring-surface" />}
  </span>;
}

const sourceLabel: Record<BlendFilter, string> = { all: "All songs", both: "Shared", member: "Individual", discovery: "Discovery" };

function Tracks({ view, selfId }: { view: BlendView; selfId: string }) {
  const player = usePlayer();
  const [filter, setFilter] = useState<BlendFilter>("all");
  const rows = useMemo(() => filterTracks(view.tracks, filter), [view.tracks, filter]);
  const items = useMemo(() => rows.map((track) => trackPlayerItem({ id: track.trackId, title: track.title, artist: track.artist, album: track.album ?? null, artworkUrl: track.artworkUrl, explicit: track.explicit })), [rows]);
  const available = (["all", "both", "member", "discovery"] as const).filter((id) => id === "all" || view.tracks.some((track) => track.source === id));
  return <>
    {available.length > 2 && <div role="group" aria-label="Filter Blend songs" className="mb-4 flex flex-wrap gap-2">
      {available.map((id) => <Chip key={id} active={filter === id} onClick={() => setFilter(id)}>{sourceLabel[id]}</Chip>)}
    </div>}
    {rows.length ? <PlaylistTrackList label={`Songs in ${view.name}`}>
      {rows.map((track, index) => {
        const item = items[index]!;
        const play = () => void player?.command({ action: "items", items, index });
        return <PlaylistTrackRow key={track.trackId} item={item}
          leading={<button type="button" aria-label={`Play ${track.title}`} disabled={!player?.ready} onClick={play}
            className="grid size-10 place-items-center rounded-full text-muted hover:bg-elevated hover:text-mint focus-visible:outline-2 focus-visible:outline-mint disabled:opacity-40"><Play className="size-4" aria-hidden /></button>}
          artworkUrl={track.artworkUrl}
          title={<button type="button" disabled={!player?.ready} onClick={play} className="block max-w-full truncate text-left font-semibold hover:underline disabled:opacity-50">{track.title}</button>}
          subtitle={<ArtistLink item={item} />}
          duration={track.durationSec ? <span>{formatDuration(track.durationSec)}</span> : undefined}
          actions={<><Attribution track={track} view={view} selfId={selfId} /><LikeButton target={{ trackId: track.trackId }} title={track.title} /><TrackMenuButton item={item} /></>} />;
      })}
    </PlaylistTrackList> : <p className="rounded-surface bg-surface p-8 text-center text-sm text-muted">No songs in this view yet.</p>}
  </>;
}

function Insights({ view, selfId }: { view: BlendView; selfId: string }) {
  const taste = view.memberTaste.filter((member) => member.topArtists.length);
  if (!view.sharedArtists.length && !taste.length) return null;
  return <section aria-label="Your taste match" className="mb-8 grid gap-4 lg:grid-cols-2">
    {!!view.sharedArtists.length && <div className="rounded-surface bg-surface p-5">
      <h2 className="font-semibold">Artists you both listen to</h2>
      <ul className="mt-3 flex flex-wrap gap-2">
        {view.sharedArtists.map((artist) => <li key={artist.name} className="flex min-h-10 items-center gap-2 rounded-full bg-elevated py-1 pl-1 pr-3 text-sm">
          {artist.imageUrl ? <Artwork track={{ artworkUrl: artist.imageUrl }} className="size-8 rounded-full" />
            : <span aria-hidden className="grid size-8 place-items-center rounded-full bg-hover text-xs font-bold">{[...artist.name][0]?.toUpperCase()}</span>}
          <span className="truncate">{artist.name}</span>
        </li>)}
      </ul>
    </div>}
    {!!taste.length && <div className="rounded-surface bg-surface p-5">
      <h2 className="font-semibold">Everyone’s taste</h2>
      <ul className="mt-3 space-y-3">
        {taste.map((member) => <li key={member.userId} className="flex items-start gap-3">
          <Avatar {...member} ring="ring-surface" />
          <p className="min-w-0 text-sm"><span className="font-semibold">{member.userId === selfId ? "You" : member.name}</span>
            <span className="text-muted"> {member.userId === selfId ? "listen" : "listens"} to {member.topArtists.slice(0, 4).join(", ")}</span></p>
        </li>)}
      </ul>
    </div>}
  </section>;
}

function ActiveBlend({ view, selfId, onChange }: { view: BlendView; selfId: string; onChange: (view: BlendView) => void }) {
  const player = usePlayer();
  const { showToast } = useToast();
  const [now] = useState(() => Date.now());
  const [refreshing, setRefreshing] = useState(false);
  const [renaming, setRenaming] = useState(false), [renameBusy, setRenameBusy] = useState(false), [renameError, setRenameError] = useState("");
  const [inviting, setInviting] = useState(false);
  const [leaving, setLeaving] = useState(false);
  const [leaveBusy, setLeaveBusy] = useState(false);
  const playable = view.tracks.length > 0;
  const items = useMemo(() => view.tracks.map((track) => trackPlayerItem({ id: track.trackId, title: track.title, artist: track.artist, album: track.album ?? null, artworkUrl: track.artworkUrl, explicit: track.explicit })), [view.tracks]);
  const play = (shuffle: boolean) => player?.command({ action: "items", items: shuffle ? shuffled(items) : items });
  const refresh = useCallback(async () => {
    setRefreshing(true);
    try { onChange(await refreshBlend(view.id)); showToast("Blend refreshed", "success"); }
    catch (failure) { showToast(message(failure, "The Blend couldn’t be refreshed. Try again."), "error"); }
    finally { setRefreshing(false); }
  }, [view.id, onChange, showToast]);
  const rename = async (name: string) => {
    setRenameBusy(true); setRenameError("");
    try { onChange(await renameBlend(view.id, name)); setRenaming(false); }
    catch (failure) { setRenameError(message(failure, "The Blend couldn’t be renamed.")); }
    finally { setRenameBusy(false); }
  };
  const more = useActionMenu(view.name, [
    { label: "Rename", onSelect: () => { setRenameError(""); setRenaming(true); } },
    { label: "Refresh now", disabled: refreshing, onSelect: () => void refresh() },
    { label: "Leave Blend", onSelect: () => setLeaving(true), danger: true },
  ]);
  const cover = view.artworkUrls.length >= 2
    ? <span className="grid size-full grid-cols-2 grid-rows-2">{view.artworkUrls.slice(0, 4).map((url) => <Artwork key={url} track={{ artworkUrl: url }} eager className="size-full rounded-none" />)}</span>
    : <BlendCover members={view.members} className="size-full" />;
  const note = refreshNote(view, now);
  const refreshedAt = blendTimeMs(view.refreshedAt);
  return <section className="mx-auto max-w-6xl" aria-label={view.name}>
    <CollectionHeader title={view.name} artworkUrl={view.artworkUrls[0] ?? null} artwork={<div className="size-full overflow-hidden" aria-hidden>{cover}</div>}
      eyebrow={<span className="text-sm font-semibold text-muted">Blend</span>}
      description={view.matchLabel ? <p>{view.matchLabel}</p> : undefined}
      metadata={<div className="flex flex-wrap items-center gap-2">
        <BlendAvatars members={view.members} size="md" ring="ring-bg" />
        <span className="font-semibold text-fg">{memberNames(view.members, selfId)}</span>
        <span aria-hidden>·</span>
        <span>{view.trackCount === 1 ? "1 song" : `${view.trackCount.toLocaleString()} songs`}</span>
      </div>} />
    <PlaylistActions title={view.name} disabled={!player?.ready || player.busy || !playable} onPlay={() => void play(false)} onShuffle={() => void play(true)}>
      {!blendFull(view) && <Button type="button" variant="secondary" size="sm" onClick={() => setInviting(true)}><UserPlus className="size-4" aria-hidden />Invite</Button>}
      {more.trigger({ className: "sm:opacity-100" })}{more.menu}
    </PlaylistActions>

    <div className="mb-8 flex flex-col items-center gap-5 rounded-surface bg-surface p-5 sm:flex-row">
      <MatchRing percent={view.matchPercent} />
      <div className="min-w-0 text-center sm:text-left">
        <p className="text-xs font-semibold uppercase tracking-wide text-muted">Taste match</p>
        <p className="mt-1 text-xl font-bold">{view.matchLabel || (typeof view.matchPercent === "number" ? `${Math.round(view.matchPercent)}% match` : "Working out your match")}</p>
        <p className="mt-1 text-sm text-muted">{note}{refreshedAt > 0 && ` · last updated ${new Date(refreshedAt).toLocaleDateString(undefined, { month: "short", day: "numeric" })}`}</p>
      </div>
    </div>

    <Insights view={view} selfId={selfId} />
    {playable ? <Tracks view={view} selfId={selfId} />
      : <div className="grid place-items-center gap-3 rounded-3xl border border-dashed border-line/60 py-16 text-center">
        <Sparkles className="size-8 text-mint" aria-hidden />
        <p className="font-semibold">Your Blend is still being made</p>
        <p className="max-w-sm text-sm text-muted">Songs appear once everyone has some listening history. You can refresh any time.</p>
      </div>}

    {renaming && <RenameDialog heading="Rename Blend" title={view.name} maxLength={60} busy={renameBusy} error={renameError} onClose={() => setRenaming(false)} onSave={(name) => void rename(name)} />}
    <Dialog open={inviting} onOpenChange={setInviting} title="Invite to Blend"><InviteCard view={view} onChange={onChange} /></Dialog>
    <ConfirmDialog open={leaving} onOpenChange={setLeaving} title="Leave this Blend?" confirmLabel="Leave Blend" busy={leaveBusy}
      description="It disappears from your library. The others keep their Blend, and you can rejoin with an invite link."
      onConfirm={async () => {
        setLeaveBusy(true);
        try { await leaveBlend(view.id); navigate("/app/collection", true); }
        catch (failure) { showToast(message(failure, "You couldn’t leave the Blend."), "error"); setLeaveBusy(false); setLeaving(false); }
      }} />
  </section>;
}

/** /app/blends/<id>: the invite screen while pending, the merged playlist once someone joins. */
export function BlendDetailPage({ id, selfId }: { id: string; selfId: string }) {
  const [view, setView] = useState<BlendView | null>(null);
  const [error, setError] = useState<{ message: string; missing: boolean } | null>(null);
  const [retry, setRetry] = useState(0);
  const pending = view?.status === "pending";
  useEffect(() => {
    const controller = new AbortController();
    void getBlend(id, controller.signal).then((value) => { setView(value); setError(null); })
      .catch((failure: unknown) => { if (!controller.signal.aborted) setError({ message: message(failure, "The Blend couldn’t be loaded."), missing: failure instanceof BlendError && failure.status === 404 }); });
    return () => controller.abort();
  }, [id, retry]);
  useEffect(() => {
    if (!pending) return;
    const timer = window.setInterval(() => {
      if (document.visibilityState === "visible") void getBlend(id).then(setView).catch(() => undefined);
    }, 8_000);
    return () => window.clearInterval(timer);
  }, [id, pending]);
  if (error && !view) return <div className="mx-auto max-w-md px-2 py-16 text-center">
    <BlendCover members={[]} className="mx-auto size-24 rounded-3xl" />
    <p className="mt-6 text-2xl font-bold tracking-tight">{error.missing ? "Blend not found" : "Couldn’t load this Blend"}</p>
    <p role="alert" className="mt-2 text-sm text-muted">{error.missing ? "It may have been left or the link is wrong." : error.message}</p>
    <div className="mt-6 flex justify-center gap-2">
      {!error.missing && <Button variant="secondary" onClick={() => setRetry((value) => value + 1)}>Try again</Button>}
      <Link href="/app/collection" className={`inline-flex min-h-11 items-center rounded-full px-4 text-sm font-semibold hover:bg-hover ${focus}`}>Your library</Link>
    </div>
  </div>;
  if (!view) return <div role="status" aria-label="Loading your Blend" className="mx-auto max-w-6xl">
    <BackButton />
    <div className="mb-6 flex gap-6"><Skeleton className="size-40 rounded-xl sm:size-56" /><div className="grid flex-1 content-end gap-3"><Skeleton className="h-10 w-2/3 rounded" /><Skeleton className="h-4 w-1/3 rounded" /></div></div>
    <Skeleton className="h-28 w-full rounded-surface" />
  </div>;
  return <div className="mx-auto max-w-6xl">
    <BackButton />
    {pending ? <PendingBlend view={view} onChange={setView} /> : <ActiveBlend view={view} selfId={selfId} onChange={setView} />}
  </div>;
}

/** "Create a Blend" button for the Library header. */
export function CreateBlendButton({ className = "" }: { className?: string }) {
  const { create, busy } = useCreateBlend();
  return <button type="button" disabled={busy} onClick={() => void create()}
    className={`inline-flex min-h-11 items-center gap-2 rounded-full bg-elevated px-5 text-sm font-bold hover:bg-hover disabled:opacity-40 ${focus} ${className}`}>
    <Blend className="size-4" aria-hidden />Create a Blend
  </button>;
}
