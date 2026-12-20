import { useEffect, useState } from "react";
import { Trash2 } from "lucide-react";
import { otherAppsSchema, type OtherApps } from "@mint/client";
import * as z from "zod";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { timeAgo } from "@/lib/format";
import { CopyField } from "./agent-access";

const focus = "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-action";
const pill = `inline-flex min-h-11 items-center gap-2 rounded-full bg-elevated px-4 text-sm font-semibold hover:bg-hover disabled:opacity-40 ${focus}`;

export async function otherApps(change?: { name: string } | { remove: string }, fetcher: typeof fetch = fetch): Promise<OtherApps> {
  const remove = change && "remove" in change ? change.remove : null;
  const response = await fetcher(`/api/music/other-apps${remove ? `/${encodeURIComponent(remove)}` : ""}`, {
    method: remove ? "DELETE" : change ? "POST" : "GET", cache: "no-store", credentials: "same-origin",
    ...(change && !remove ? { headers: { "content-type": "application/json" }, body: JSON.stringify(change) } : {}),
  }).catch(() => { throw new Error("Couldn’t reach Mint. Check your connection and try again."); });
  const body: unknown = await response.json().catch(() => null);
  if (!response.ok) {
    const error = z.object({ error: z.string() }).safeParse(body);
    throw new Error(error.success ? error.data.error : "That didn’t work. Try again.");
  }
  const result = otherAppsSchema.safeParse(body);
  if (!result.success) throw new Error("Mint sent an answer this page can’t read. Reload and try again.");
  return result.data;
}

/** Passwords for Subsonic apps. Shows nothing unless the server allows them. */
export function OtherMusicApps() {
  const [data, setData] = useState<OtherApps | null>(null);
  const [name, setName] = useState<string | null>(null);
  const [remove, setRemove] = useState<OtherApps["apps"][number] | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  useEffect(() => {
    let active = true;
    // Most servers have this off, so a failed look stays quiet; the page around it says when Mint is out of reach.
    void otherApps().then((next) => { if (active) setData(next); }, () => undefined);
    return () => { active = false; };
  }, []);

  const change = async (value: { name: string } | { remove: string }) => {
    setBusy(true); setError("");
    try { setData(await otherApps(value)); setName(null); }
    catch (failure) { setError(failure instanceof Error ? failure.message : "That didn’t work. Try again."); }
    setRemove(null); setBusy(false);
  };

  if (!data?.enabled) return null;
  return <section className="space-y-3 border-t border-line/50 pt-5">
    <div className="flex flex-wrap items-center justify-between gap-3">
      <div className="min-w-0">
        <h3 className="text-sm font-bold">Other music apps</h3>
        <p className="mt-0.5 text-xs text-muted">Play your library in an app that works with Subsonic, such as Symfonium or Feishin.</p>
      </div>
      {name === null && <button type="button" className={pill} disabled={busy} onClick={() => { setName(""); setError(""); }}>Connect an app</button>}
    </div>
    {name !== null && <form className="flex flex-wrap items-end gap-3" onSubmit={(event) => { event.preventDefault(); void change({ name: name.trim() }); }}>
      <label className="min-w-48 flex-1 text-sm font-semibold">App name
        <input autoFocus required maxLength={60} value={name} placeholder="Symfonium" onChange={(event) => setName(event.target.value)}
          className={`mt-1 block min-h-11 w-full rounded-lg border border-line/60 bg-elevated px-3 font-normal ${focus}`} />
      </label>
      <button type="submit" disabled={busy || !name.trim()} className={`${pill} bg-mint text-mint-ink hover:bg-mint-strong`}>{busy ? "Making…" : "Make password"}</button>
      <button type="button" className={pill} disabled={busy} onClick={() => setName(null)}>Cancel</button>
    </form>}
    {error && <p role="alert" className="text-sm text-danger">{error}</p>}
    {data.password && <div role="status" className="space-y-3 rounded-2xl border border-mint/40 bg-mint/[0.06] p-4 sm:p-5">
      <p className="text-sm font-semibold">Enter these in the app now. The password won’t be shown again.</p>
      <CopyField label="Server" value={window.location.origin} />
      <CopyField label="Username" value={data.username} />
      <CopyField label="Password" value={data.password} />
    </div>}
    {data.apps.length > 0 && <ul className="divide-y divide-line/50 overflow-hidden rounded-2xl border border-line/50 bg-bg/50">
      {data.apps.map((app) => <li key={app.id} className="flex items-center gap-3 px-4 py-2 sm:px-5">
        <div className="min-w-0 flex-1">
          <p className="truncate text-sm font-semibold">{app.name}</p>
          <p className="text-xs text-muted">{app.lastUsedAt ? `Last used ${timeAgo(app.lastUsedAt)}` : "Not used yet"}</p>
        </div>
        <button type="button" aria-label={`Disconnect ${app.name}`} disabled={busy} onClick={() => setRemove(app)}
          className={`grid size-11 place-items-center rounded-full text-danger hover:bg-elevated disabled:opacity-40 ${focus}`}><Trash2 className="size-4" aria-hidden /></button>
      </li>)}
    </ul>}
    <ConfirmDialog open={remove !== null} onClose={() => setRemove(null)} busy={busy} title={`Disconnect ${remove?.name ?? "app"}?`}
      description="Its password stops working right away." confirmLabel="Disconnect" onConfirm={() => remove ? change({ remove: remove.id }) : undefined} />
  </section>;
}
