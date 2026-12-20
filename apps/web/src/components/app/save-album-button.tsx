"use client";

import { useEffect, useState } from "react";
import { Heart } from "lucide-react";

/** Saves an album to Your Library and queues every song on it for import; no song is liked. */
export function SaveAlbumButton({ albumId, title, onSaved }: { albumId: string; title: string; onSaved?(): void }) {
  const [saved, setSaved] = useState<boolean | null>(null);
  const [busy, setBusy] = useState(false);
  const [status, setStatus] = useState("");
  const endpoint = `/api/music/albums/${encodeURIComponent(albumId)}`;
  useEffect(() => {
    const controller = new AbortController();
    fetch(endpoint, { cache: "no-store", credentials: "same-origin", signal: controller.signal })
      .then(async (response) => { if (response.ok) setSaved(!!(await response.json()).saved); })
      .catch(() => undefined);
    return () => controller.abort();
  }, [endpoint]);
  const toggle = async () => {
    const next = !saved;
    setBusy(true); setSaved(next); setStatus(next ? "Adding the album and its songs…" : "");
    try {
      const response = await fetch(endpoint, { method: next ? "PUT" : "DELETE", cache: "no-store", credentials: "same-origin" });
      const body = await response.json().catch(() => ({}));
      if (!response.ok) throw new Error(typeof body.error === "string" ? body.error : "Your library could not be updated.");
      if (next) {
        const adding = (body.queued ?? 0) + (body.importing ?? 0);
        setStatus(adding ? `Added to Your Library · importing ${adding} ${adding === 1 ? "song" : "songs"}` : "Added to Your Library");
        onSaved?.();
      } else setStatus("Removed from Your Library");
    } catch (error) {
      setSaved(!next);
      setStatus(error instanceof Error ? error.message : "Your library could not be updated.");
    } finally { setBusy(false); }
  };
  return <>
    <button type="button" aria-pressed={!!saved} aria-busy={busy} disabled={saved === null || busy}
      aria-label={saved ? `Remove ${title} from Your Library` : `Save ${title} to Your Library`} onClick={() => void toggle()}
      className={`grid size-11 place-items-center rounded-full hover:text-fg disabled:opacity-60 ${saved ? "text-mint" : "text-muted"}`}>
      <Heart className="size-6" fill={saved ? "currentColor" : "none"} aria-hidden />
    </button>
    <span role="status" className="text-sm text-muted">{status}</span>
  </>;
}
