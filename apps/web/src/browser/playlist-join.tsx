import React, { useEffect, useState } from "react";
import { ListMusic } from "lucide-react";
import { coverUrls } from "@mint/client/library";
import type { PlaylistRole } from "@mint/client/playlists";
import { PlaylistCover } from "@/components/artwork";
import { Button, Skeleton } from "@/components/ui/primitives";
import { musicRequest } from "@/lib/music-client";
import Link from "./link";
import { navigate } from "./navigation";
import { errorMessage, pillButton, playlistHref } from "./playlist-actions";

type Shared = { id: string; title: string; ownerName: string; songs: number; canEdit: boolean; role: PlaylistRole | null; artworkUrl: string | null; artworkUrls?: string[] };
const problem = (failure: unknown) => failure instanceof TypeError ? "Check your connection and try again." : errorMessage(failure);

/** What a playlist's share link opens: /app/playlist/<code>. People already on the playlist go straight to it. */
export function PlaylistJoinPage({ code }: { code: string }) {
  const [shared, setShared] = useState<Shared | null>(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const path = `shared-playlists/${encodeURIComponent(code)}`;
  useEffect(() => {
    let active = true;
    void musicRequest<Shared>(path).then((found) => {
      if (!active) return;
      if (found.role) navigate(playlistHref(found.id), true);
      else setShared(found);
    }).catch((failure: unknown) => { if (active) setError(problem(failure)); });
    return () => { active = false; };
  }, [path, attempt]);
  const open = async () => {
    setBusy(true); setError("");
    try { navigate(playlistHref((await musicRequest<{ id: string }>(path, "POST")).id), true); }
    catch (failure) { setError(problem(failure)); setBusy(false); }
  };
  return <div className="mx-auto flex max-w-md flex-col items-center px-2 py-10 text-center sm:py-16">
    {shared ? <>
      <PlaylistCover urls={coverUrls(shared)} icon={<ListMusic className="size-16" />} eager className="size-56 rounded-xl shadow-raised" />
      <p className="mt-6 text-sm text-muted"><span className="font-semibold text-fg">{shared.ownerName}</span> shared a playlist with you</p>
      <h1 className="mt-2 max-w-full break-words text-3xl font-extrabold tracking-tight">{shared.title}</h1>
      <p className="mt-2 text-sm text-muted">{shared.songs} {shared.songs === 1 ? "song" : "songs"}{shared.canEdit && " · You can add and change songs"}</p>
      <Button className="mt-8 min-w-40" size="lg" loading={busy} onClick={() => void open()}>Open playlist</Button>
      {error && <p role="alert" className="mt-4 text-sm text-danger">{error}</p>}
    </> : error ? <>
      <h1 className="text-2xl font-bold tracking-tight">This playlist couldn’t be opened</h1>
      <p role="alert" className="mt-2 text-sm text-muted">{error}</p>
      <button type="button" className={`mt-6 ${pillButton}`} onClick={() => { setError(""); setAttempt((value) => value + 1); }}>Try again</button>
    </> : <div role="status" aria-label="Opening the playlist" className="grid w-full place-items-center gap-4">
      <Skeleton className="size-56 rounded-xl" /><Skeleton className="h-6 w-48 rounded" /><Skeleton className="h-4 w-32 rounded" />
    </div>}
    <Link href="/app/collection" className="mt-8 inline-flex min-h-11 items-center rounded-full px-3 text-sm text-muted hover:text-fg focus-visible:outline-2 focus-visible:outline-mint">Your Library</Link>
  </div>;
}
