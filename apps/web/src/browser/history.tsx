"use client";

import * as React from "react";
import { playDays, playTime, removePlaysLabel } from "@mint/client/history";
import { MusicTrackList } from "@/components/app/music-track-list";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { HISTORY_MAX_PAGE, HISTORY_PAGE_SIZE, listenBrainzAccount, type ListenBrainz } from "./history-api";
import { HistoryState, type BrowserHistoryState } from "./history-state";

const card = "rounded-xl border border-line/50 bg-bg/50 p-4 sm:p-5";
const button = "inline-flex min-h-11 shrink-0 items-center gap-2 rounded-full bg-elevated px-4 py-2 text-sm font-semibold hover:bg-hover focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-action disabled:opacity-40";
type Confirmation = { kind: "all" } | { kind: "entry"; ids: string[]; title: string };

/** One quiet line until someone asks to connect. Plays are sent by the server, so every device counts. */
function ListenBrainzSetting() {
  const [account, setAccount] = React.useState<ListenBrainz | null>(null);
  const [token, setToken] = React.useState<string | null>(null);
  const [busy, setBusy] = React.useState(true);
  const [error, setError] = React.useState("");

  const run = React.useCallback(async (change?: string | null) => {
    setBusy(true); setError("");
    try { setAccount(await listenBrainzAccount(change)); setToken(null); }
    catch (failure) { setError(failure instanceof Error ? failure.message : "ListenBrainz settings could not be loaded."); }
    setBusy(false);
  }, []);
  React.useEffect(() => { void run(); }, [run]);

  return <div className="mt-4 border-t border-line/60 pt-4">
    <div className="flex min-h-11 flex-wrap items-center justify-between gap-3">
      <div className="min-w-0">
        <h3 className="text-sm font-semibold">ListenBrainz</h3>
        <p className={`mt-0.5 text-xs leading-relaxed ${account?.refused ? "text-warn" : "text-muted"}`}>
          {account?.refused ? "ListenBrainz no longer accepts your token. Connect again to keep saving plays."
            : account?.username ? <>New plays are also saved to <a className="font-semibold text-fg hover:underline" target="_blank" rel="noreferrer"
                href={`https://listenbrainz.org/user/${encodeURIComponent(account.username)}/`}>{account.username}</a>.</>
            : "Also save new plays to your ListenBrainz profile. Private sessions are never sent."}
        </p>
      </div>
      <div className="flex flex-wrap gap-2">
        {account && (!account.username || account.refused) && token === null && <button type="button" className={button} disabled={busy} onClick={() => setToken("")}>Connect</button>}
        {account?.username && <button type="button" className={button} disabled={busy} onClick={() => void run(null)}>Disconnect</button>}
        {!account && !busy && <button type="button" className={button} onClick={() => void run()}>Retry</button>}
      </div>
    </div>
    {token !== null && <form className="mt-3 flex flex-wrap items-end gap-3" onSubmit={(event) => { event.preventDefault(); void run(token.trim()); }}>
      <label className="min-w-48 flex-1 text-sm font-semibold">User token
        <input type="password" autoComplete="off" autoFocus required maxLength={200} value={token} onChange={(event) => setToken(event.target.value)}
          className="mt-1 block min-h-11 w-full rounded-lg border border-line/60 bg-elevated px-3 font-normal" />
      </label>
      <button type="submit" className={`${button} bg-mint text-mint-ink hover:bg-mint`} disabled={busy || !token.trim()}>{busy ? "Connecting…" : "Connect"}</button>
      <button type="button" className={button} disabled={busy} onClick={() => { setToken(null); setError(""); }}>Cancel</button>
      <a className="w-full text-xs text-muted hover:text-fg hover:underline" href="https://listenbrainz.org/settings/" target="_blank" rel="noreferrer">Copy your token from ListenBrainz settings</a>
    </form>}
    {error && <p role="alert" className="mt-3 text-sm text-warn">{error}</p>}
  </div>;
}

/** Listening history controls and plays, rendered as a Settings section body. */
export function BrowserListeningHistory() {
  const [state, setState] = React.useState<BrowserHistoryState>({
    entries: null, privateSession: null, page: 0, busy: true, saving: false, error: "", notice: "",
  });
  const [confirmation, setConfirmation] = React.useState<Confirmation | null>(null);
  const controller = React.useRef<HistoryState | null>(null);

  React.useEffect(() => {
    const current = new HistoryState(setState, () => {
      window.dispatchEvent(new CustomEvent("mint:private-session"));
    });
    controller.current = current;
    void current.load(0);
    return () => { current.dispose(); controller.current = null; };
  }, []);

  const visible = state.entries?.slice(0, HISTORY_PAGE_SIZE);
  const days = playDays(visible ?? [], ({ event }) => event);
  return <div className="space-y-4">
    {state.privateSession !== null && <div className={card}>
      <div className="flex min-h-11 flex-wrap items-center justify-between gap-3">
        <div className="min-w-0">
          <h3 className="text-sm font-semibold">Private session</h3>
          <p className="mt-0.5 text-xs leading-relaxed text-muted">
            {state.privateSession ? "On. New plays aren’t recorded. Existing history stays until you delete it." : "Pause history while you listen. New plays won’t be recorded."}
          </p>
        </div>
        <button type="button" className={`${button} ${state.privateSession ? "bg-mint text-mint-ink hover:bg-mint" : ""}`}
          aria-pressed={state.privateSession} disabled={state.busy}
          onClick={() => void controller.current?.change({ kind: "private", value: !state.privateSession })}>
          {state.privateSession ? "End private session" : "Start private session"}
        </button>
      </div>
      <div className="mt-4 flex min-h-11 flex-wrap items-center justify-between gap-3 border-t border-line/60 pt-4">
        <div className="min-w-0">
          <h3 className="text-sm font-semibold">Clear history</h3>
          <p className="mt-0.5 text-xs leading-relaxed text-muted">Permanently delete every recorded play.</p>
        </div>
        <button type="button" className={`${button} text-danger`} disabled={state.busy || (!state.entries?.length && state.page === 0)}
          onClick={() => setConfirmation({ kind: "all" })}>Delete all history</button>
      </div>
      <ListenBrainzSetting />
    </div>}
    {state.error && <div role="alert" className="text-sm text-warn">
      <p>{state.error}</p>
      {!state.entries && <button type="button" className={`${button} mt-3`} disabled={state.busy}
        onClick={() => void controller.current?.load()}>Retry loading history</button>}
    </div>}
    {state.busy && <p role="status" className="text-sm text-muted">{state.saving ? "Updating your history…" : "Loading listening history…"}</p>}
    {state.notice && <p role="status" className="text-sm text-muted">{state.notice}</p>}
    {visible && !visible.length && !state.busy && <div className={`${card} py-8 text-center`}>
      <h3 className="text-lg font-bold">{state.page ? "No plays on this page." : "A fresh start."}</h3>
      <p className="mx-auto mt-2 max-w-prose text-sm text-muted">
        {state.page ? "Return to an earlier page to see your listening history." : "Play a song for at least a second outside a private session to begin your history."}
      </p>
    </div>}
    {days.map(({ label, rows }) => <div key={label}><h3 className="mb-2 text-lg font-bold">{label}</h3>
      <MusicTrackList label={`Played ${label}`} entries={rows.map(({ play, at, ids }) => ({ key: ids[0]!, track: play.track, reason: playTime(at, ids.length) }))}
        menuOptions={(_key, track, index) => ({ extraActions: [{ label: removePlaysLabel(rows[index]!.ids.length), danger: true,
          onSelect: () => setConfirmation({ kind: "entry", ids: rows[index]!.ids, title: track.title }) }] })} /></div>)}
    {state.entries && (state.page > 0 || state.entries.length > HISTORY_PAGE_SIZE) && <nav aria-label="Listening history pages" className="flex flex-wrap items-center gap-2">
      <button type="button" className={button} disabled={state.busy || state.page === 0}
        onClick={() => void controller.current?.load(state.page - 1)}>Previous</button>
      <span className="text-sm text-muted">Page {state.page + 1}</span>
      <button type="button" className={button} disabled={state.busy || state.entries.length <= HISTORY_PAGE_SIZE || state.page >= HISTORY_MAX_PAGE}
        onClick={() => void controller.current?.load(state.page + 1)}>Next</button>
    </nav>}
    <ConfirmDialog open={confirmation !== null} onOpenChange={(open) => { if (!open) setConfirmation(null); }}
      title={confirmation?.kind === "entry" ? `Remove "${confirmation.title}" from your history?` : "Delete all listening history?"}
      description={confirmation?.kind === "entry" ? confirmation.ids.length > 1 ? `This permanently removes these ${confirmation.ids.length} plays.` : "This permanently removes this play." : "This permanently deletes all recorded plays."}
      confirmLabel={confirmation?.kind === "entry" ? "Remove" : "Delete all history"}
      onConfirm={() => {
        if (!confirmation) return;
        const eventIds = confirmation.kind === "entry" ? confirmation.ids : null;
        setConfirmation(null);
        void controller.current?.change({ kind: "delete", eventIds });
      }} />
  </div>;
}
