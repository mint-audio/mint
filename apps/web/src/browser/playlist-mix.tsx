import { useCallback, useEffect, useRef, useState } from "react";
import type { TrackView } from "@mint/core/events";
import { ENHANCE, enhanceApi, enhanceKey, enhancePicks, enhanceText, readEnhanced, type Enhanced } from "@mint/client/enhance";
import { Check, Plus, RefreshCw, Sparkles, X } from "lucide-react";

type Stored = Enhanced<TrackView>;
const storage = () => { try { return window.localStorage; } catch { return null; } };
function read(id: string): Stored {
  try { return readEnhanced(JSON.parse(storage()?.getItem(`mint:${enhanceKey(id)}`) ?? "null")); } catch { return readEnhanced(null); }
}
function write(id: string, value: Stored) {
  try { storage()?.setItem(`mint:${enhanceKey(id)}`, JSON.stringify(value)); } catch { /* the choice just isn't remembered */ }
}

/**
 * Enhance for a playlist: recommendations ranked from the playlist's own songs (sonic similarity when analysis exists,
 * else your taste), shown mixed in. The choice and the current picks are remembered per playlist on this device.
 */
export function useEnhance(playlistId: string, songs: TrackView[], total: number, ready: boolean) {
  const [stored, setStored] = useState<Stored>(() => read(playlistId));
  const [failed, setFailed] = useState(false);
  const [nonce, setNonce] = useState(0);
  const latest = useRef({ songs, total });
  useEffect(() => { latest.current = { songs, total }; });
  const commit = useCallback((next: Stored) => { setStored(next); write(playlistId, next); }, [playlistId]);

  const inPlaylist = new Set(songs.map((song) => song.id));
  const picks = stored.on ? stored.picks.filter((pick) => !inPlaylist.has(pick.track.id)) : [];
  const empty = ready && songs.length === 0;
  const loading = stored.on && ready && !empty && !failed && stored.picks.length === 0;

  useEffect(() => {
    if (!stored.on || !ready || stored.picks.length > 0) return;
    const { songs: current, total: count } = latest.current;
    if (!current.length) return;
    const controller = new AbortController();
    void fetch(enhanceApi(current, nonce > 0), { credentials: "same-origin", cache: "no-store", signal: controller.signal })
      .then(async (response) => {
        if (!response.ok) throw new Error("unavailable");
        const picks = enhancePicks<TrackView>(await response.json(), current, stored.hidden, count, nonce > 0);
        setStored((now) => { const next = { ...now, picks }; write(playlistId, next); return next; });
        setFailed(picks.length === 0);
      })
      .catch((failure: unknown) => { if (!controller.signal.aborted && failure) setFailed(true); });
    return () => controller.abort();
    // The picks are fetched once per toggle or refresh, not whenever the playlist's rows change.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [stored.on, stored.picks.length, ready, nonce, playlistId]);

  const setOn = (on: boolean) => { setFailed(false); commit({ ...stored, on, picks: [] }); };
  const refresh = () => { setFailed(false); setNonce((n) => n + 1); commit({ ...stored, picks: [] }); };
  const dismiss = (trackId: string) => commit({ ...stored, hidden: [...stored.hidden, trackId], picks: stored.picks.filter((pick) => pick.track.id !== trackId) });
  const accepted = (trackIds: string[]) => commit({ ...stored, picks: stored.picks.filter((pick) => !trackIds.includes(pick.track.id)) });
  return { on: stored.on, picks, loading, failed: failed && stored.on, empty, setOn, refresh, dismiss, accepted };
}

/** Explains what Enhance is doing and gives the listener control over it: refresh, keep everything, or turn it off. */
export function EnhancePanel({ picks, loading, failed, canEdit, onRefresh, onKeepAll, onOff }: {
  picks: number; loading: boolean; failed: boolean; canEdit: boolean;
  onRefresh: () => void; onKeepAll: () => Promise<void>; onOff: () => void;
}) {
  const [keeping, setKeeping] = useState<"idle" | "busy" | "done" | string>("idle");
  const keep = () => { setKeeping("busy"); onKeepAll().then(() => setKeeping("done"), (failure: unknown) => setKeeping(failure instanceof Error ? failure.message : "Couldn’t add them.")); };
  const error = !["idle", "busy", "done"].includes(keeping) ? keeping : "";
  return <section aria-label="Enhance" className="relative mb-6 overflow-hidden rounded-3xl border border-mint/25 bg-gradient-to-br from-mint/15 via-surface/80 to-surface/60 p-4 sm:p-5">
    <div aria-hidden className="pointer-events-none absolute -right-10 -top-12 size-44 rounded-full bg-mint/20 blur-3xl" />
    <div className="relative flex flex-wrap items-center gap-4">
      <span className="grid size-12 shrink-0 place-items-center rounded-2xl bg-mint/20 text-mint"><Sparkles className="size-6" aria-hidden /></span>
      <div className="min-w-0 flex-1" role="status" aria-live="polite">
        <h2 className="text-base font-bold">{ENHANCE.title}</h2>
        <p className="text-sm text-muted">
          {enhanceText(picks, loading, failed)}
        </p>
        {error && <p role="alert" className="mt-1 text-sm text-warn">{error}</p>}
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <button type="button" onClick={onRefresh} disabled={loading} className="inline-flex min-h-10 items-center gap-2 rounded-full bg-elevated/80 px-4 text-sm font-semibold hover:bg-hover focus-visible:outline-2 focus-visible:outline-mint disabled:opacity-40">
          <RefreshCw className={`size-4 ${loading ? "animate-spin motion-reduce:animate-none" : ""}`} aria-hidden />{ENHANCE.refresh}
        </button>
        {canEdit && picks > 0 && <button type="button" onClick={keep} disabled={keeping === "busy"} className="inline-flex min-h-10 items-center gap-2 rounded-full bg-elevated/80 px-4 text-sm font-semibold hover:bg-hover focus-visible:outline-2 focus-visible:outline-mint disabled:opacity-40">
          {keeping === "done" ? <Check className="size-4 text-mint" aria-hidden /> : <Plus className="size-4" aria-hidden />}{ENHANCE.keep}
        </button>}
        <button type="button" onClick={onOff} className="inline-flex min-h-10 items-center rounded-full px-4 text-sm font-semibold text-muted hover:bg-hover hover:text-fg focus-visible:outline-2 focus-visible:outline-mint">{ENHANCE.off}</button>
      </div>
    </div>
  </section>;
}

/** Marks a suggested row and lets the listener keep it in the playlist for good. */
export function EnhancedRowActions({ title, canEdit, onAdd, onDismiss }: { title: string; canEdit: boolean; onAdd: () => Promise<void>; onDismiss: () => void }) {
  const [state, setState] = useState<"idle" | "busy" | "error">("idle");
  const add = () => { setState("busy"); onAdd().catch(() => setState("error")); };
  return <>
    <span title="Added by Enhance" className="hidden items-center gap-1 rounded-full bg-mint/15 px-2 py-0.5 text-xs font-semibold text-mint sm:inline-flex"><Sparkles className="size-3" aria-hidden />Enhanced</span>
    {canEdit && <button type="button" disabled={state === "busy"} aria-label={`Add ${title} to this playlist`} title={state === "error" ? "Couldn’t add. Try again." : "Add to this playlist"} onClick={add}
      className={`grid size-9 place-items-center rounded-full border border-line/70 hover:border-mint hover:text-mint focus-visible:outline-2 focus-visible:outline-mint disabled:opacity-40 ${state === "error" ? "text-warn" : ""}`}>
      <Plus className="size-4" aria-hidden />
    </button>}
    <button type="button" aria-label={`Remove ${title} from Enhance`} title="Not for this playlist" onClick={onDismiss}
      className="grid size-9 place-items-center rounded-full text-muted hover:bg-hover hover:text-fg focus-visible:outline-2 focus-visible:outline-mint">
      <X className="size-4" aria-hidden />
    </button>
  </>;
}
