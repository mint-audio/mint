// Admin portal → Plugins → Sources → Versions: what each plugin has proven, how many songs it would make better, and using it for all of them.
import { useCallback, useEffect, useState } from "react";
import { Layers, Loader2 } from "lucide-react";
import {
  ADMIN_VERSIONS_PATH, adminVersions, AUTO_WARNING, autoDetail, betterLine, MEMBERS_PICK, provenLine, runAsked, runLine, runNote, useAllDetail, useAllLabel, useAllWarning, watch, WHEN_ADDED,
  type AdminVersion, type AdminVersions, type WhenAdded,
} from "@mint/client/versions";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { useToast } from "@/components/ui/toast";
import { mintRequest } from "./assistant";
import { Options, says } from "./song-sources";
import { LevelPill } from "./song-versions";
import { panel, primary, secondary } from "./stations-admin/shared";

function Action({ row, busy, onUse, onStop }: { row: AdminVersion; busy: boolean; onUse: () => void; onStop: () => void }) {
  if (row.run) {
    const note = runNote(row.run);
    return <div className="grid gap-1 sm:justify-items-end sm:text-right">
      <p role="status" className="flex items-center gap-2 text-sm font-semibold tabular-nums"><Loader2 className="size-4 animate-spin text-action" aria-hidden />{runLine(row.run)}
        <button type="button" className={`${secondary} px-3`} disabled={busy} onClick={onStop} aria-label={`Stop using ${row.name} for all songs`}>Stop</button></p>
      {note && <p className="text-xs text-muted">{note}</p>}
    </div>;
  }
  return row.better > 0 && !row.most && <button type="button" className={row.best ? primary : secondary} disabled={busy} onClick={onUse}
    aria-label={`${useAllLabel(row.better)} songs with ${row.name}’s copies`}>{useAllLabel(row.better)}</button>;
}

/** The table and the choice, as drawn. */
export function VersionsView({ versions, error, whenAdded, busy, onRetry, onUse, onStop, onWhenAdded }: {
  versions: AdminVersions | null; /** Why it couldn't be loaded, or not again while a run goes on. */ error?: string | null; whenAdded: WhenAdded; busy: boolean; onRetry?: () => void; onUse: (row: AdminVersion) => void; onStop: (row: AdminVersion) => void; onWhenAdded: (value: WhenAdded) => void;
}) {
  return <section id="versions" className={`${panel} scroll-mt-6`} aria-labelledby="versions-title">
    <h2 id="versions-title" className="flex items-center gap-2 text-lg font-bold"><Layers className="size-5 text-muted" aria-hidden />Versions</h2>
    <p className="mt-1 max-w-prose text-sm text-muted">What each plugin’s copies have proven to be, and how many songs it would make better. Using one replaces those songs’ files for everybody; likes, playlists and history stay. Your server’s own music is never replaced.</p>
    {error && <div role="alert" className="mt-4 flex flex-wrap items-center gap-3 rounded-xl bg-elevated p-3 text-sm"><p className="min-w-0 flex-1">{error}</p>
      <button type="button" className={secondary} onClick={onRetry}>Try again</button></div>}
    {!versions ? !error && <div aria-label="Loading" className="mt-4 h-32 animate-pulse rounded-xl bg-elevated" />
      : !versions.rows.length ? <p className="mt-4 text-sm text-muted">No plugin brings songs yet.</p>
      : <table role="table" className="mt-3 w-full text-sm max-sm:block">
        <thead role="rowgroup" className="max-sm:sr-only"><tr role="row" className="text-left text-xs text-muted"><th role="columnheader" scope="col" className="py-2 pr-4 font-semibold">Plugin</th>
          <th role="columnheader" scope="col" className="py-2 pr-4 font-semibold">Has proven</th><th role="columnheader" scope="col" className="py-2 pr-4 font-semibold">Better than what plays</th>
          <th role="columnheader" scope="col" className="py-2"><span className="sr-only">Action</span></th></tr></thead>
        {/* On a phone each plugin is a block of its own, so that its button is never out of sight. */}
        <tbody role="rowgroup" className="max-sm:block">{versions.rows.map((row) => <tr key={row.source} role="row" className="border-t border-line/40 max-sm:grid max-sm:gap-2 max-sm:py-4">
          <th role="rowheader" scope="row" className="text-left font-semibold max-sm:text-base sm:py-3 sm:pr-4">{row.name}</th>
          <td role="cell" className="sm:py-3 sm:pr-4"><span className="flex flex-wrap items-center gap-2"><LevelPill level={row.level} /><span className="tabular-nums text-muted">{provenLine(row)}</span></span></td>
          <td role="cell" className={`tabular-nums sm:py-3 sm:pr-4 ${row.most || (!row.better && !row.run) ? "text-muted" : ""}`}>{!row.most && <span aria-hidden className="text-muted sm:hidden">Better than what plays: </span>}{betterLine(row)}</td>
          <td role="cell" className="empty:hidden sm:py-3 sm:text-right sm:empty:table-cell"><Action row={row} busy={busy} onUse={() => onUse(row)} onStop={() => onStop(row)} /></td>
        </tr>)}</tbody>
      </table>}
    <div className="mt-5 border-t border-line/40 pt-4">
      <h3 className="mb-2 text-sm font-bold">When a plugin with better copies is added</h3>
      <Options columns label="When a plugin with better copies is added" name="when-added" value={whenAdded} options={WHEN_ADDED} onChange={onWhenAdded} />
      <p className="mt-3 text-sm text-muted">{MEMBERS_PICK}</p>
    </div>
  </section>;
}

export function Versions({ whenAdded, onWhenAdded }: { whenAdded: WhenAdded; onWhenAdded: (value: WhenAdded) => void }) {
  const { showToast } = useToast();
  const [versions, setVersions] = useState<AdminVersions | null>(null), [busy, setBusy] = useState(false), [round, setRound] = useState(0), [error, setError] = useState<string | null>(null);
  // What waits for a yes: a plugin for all songs, or Mint doing it by itself.
  const [asking, setAsking] = useState<AdminVersion | "auto" | null>(null);
  const failed = useCallback((failure: unknown) => showToast(says(failure), "error"), [showToast]);
  useEffect(() => watch({ load: () => mintRequest(ADMIN_VERSIONS_PATH), read: adminVersions, again: ({ rows }) => rows.some(({ run }) => run), every: 3000,
    show: (shown) => { setVersions(shown); setError(null); }, failed: (failure) => setError(says(failure)) }), [round]);
  const loaded = !!versions;
  // A notice links here.
  useEffect(() => { if (loaded && window.location.hash === "#versions") document.getElementById("versions")?.scrollIntoView(); }, [loaded]);
  const run = async (method: "POST" | "DELETE", row: AdminVersion) => {
    setBusy(true);
    try {
      const said = method === "POST" ? runAsked(await mintRequest(ADMIN_VERSIONS_PATH, method, { source: row.source }), row) : void await mintRequest(ADMIN_VERSIONS_PATH, method, { source: row.source });
      if (said) showToast(said);
      setRound((next) => next + 1);
    } catch (failure) { failed(failure); } finally { setBusy(false); }
  };
  const sure = () => {
    if (asking === "auto") onWhenAdded("auto"); else if (asking) void run("POST", asking);
    setAsking(null);
  };
  return <><VersionsView versions={versions} error={error} whenAdded={whenAdded} busy={busy} onRetry={() => { setError(null); setRound((next) => next + 1); }} onUse={setAsking} onStop={(row) => void run("DELETE", row)} onWhenAdded={(value) => value === "auto" && whenAdded !== "auto" ? setAsking("auto") : onWhenAdded(value)} />
    <ConfirmDialog open={asking !== null} onOpenChange={(open) => { if (!open) setAsking(null); }} tone="primary"
      title={asking === "auto" ? AUTO_WARNING : asking ? useAllWarning(asking) : ""} description={asking === "auto" ? autoDetail(versions) : asking ? useAllDetail(asking, versions?.free ?? null) : ""}
      confirmLabel={asking === "auto" ? "Use them by itself" : "Replace them"} onConfirm={sure} /></>;
}
