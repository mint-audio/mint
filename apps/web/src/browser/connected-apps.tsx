/** Settings → Apps: what you let in, and the apps you build that sign people in with Mint. */
import { useCallback, useEffect, useState } from "react";
import { KeyRound, Plus, Trash2, Unplug } from "lucide-react";
import * as z from "zod";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { Switch } from "@/components/ui/interactive";
import { CopyField, request } from "./agent-access";

const connection = z.object({ id: z.uuid(), name: z.string(), homepage: z.string().nullable(), can: z.array(z.string()), createdAt: z.string(), lastUsedAt: z.string().nullable() });
const app = z.object({ id: z.string(), name: z.string(), homepage: z.string().nullable(), redirectUris: z.array(z.string()), secret: z.boolean(), members: z.number() });
type Connection = z.infer<typeof connection>;
type App = z.infer<typeof app>;

const card = "theme-edge rounded-xl border border-line/50 bg-bg/50";
const button = "inline-flex min-h-11 items-center justify-center gap-2 rounded-full px-4 text-sm font-semibold focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-mint disabled:opacity-40";
const field = "mt-1 block min-h-11 w-full rounded-lg border border-line/60 bg-elevated px-3 py-2 font-normal";
const said = (failure: unknown) => failure instanceof Error && failure.name === "Error" ? failure.message : "Couldn’t reach Mint. Try again.";

export function ConnectedApps() {
  const [list, setList] = useState<Connection[] | null>(null);
  const [leaving, setLeaving] = useState<Connection | null>(null);
  const [error, setError] = useState("");
  const load = useCallback(async () => {
    try { setList(z.object({ connections: z.array(connection) }).parse(await request("/api/oauth/connections", "GET")).connections); setError(""); } catch (failure) { setError(said(failure)); }
  }, []);
  useEffect(() => { void load(); }, [load]);
  const end = async (item: Connection) => { setLeaving(null); try { await request(`/api/oauth/connections/${item.id}`, "DELETE"); await load(); } catch (failure) { setError(said(failure)); } };
  return <section aria-labelledby="connected-apps">
    <h3 id="connected-apps" className="text-lg font-bold">Connected apps</h3>
    <p className="mt-1 mb-3 text-sm text-muted">Apps you signed in to with Mint.</p>
    <ul className={`${card} divide-y divide-line/50`}>
      {!list ? <li className="p-4 text-sm text-muted">{error || "Loading…"}</li> : !list.length ? <li className="p-4 text-sm text-muted">Nothing is connected to your account.</li>
        : list.map((item) => <li key={item.id} className="flex items-center gap-3 px-4 py-3 sm:px-5">
          <div className="min-w-0 flex-1">
            <p className="truncate font-semibold">{item.homepage ? <a href={item.homepage} target="_blank" rel="noreferrer" className="hover:underline">{item.name}</a> : item.name}</p>
            <p className="text-xs text-muted">{item.can.join(" · ")}</p>
            <p className="text-xs text-muted">{item.lastUsedAt ? `Last used ${new Date(item.lastUsedAt).toLocaleString()}` : `Connected ${new Date(item.createdAt).toLocaleDateString()}`}</p>
          </div>
          <button type="button" className={`${button} px-3 text-danger`} onClick={() => setLeaving(item)}><Unplug aria-hidden className="size-5" />Disconnect</button>
        </li>)}
    </ul>
    {list && error && <p role="alert" className="mt-2 text-sm text-danger">{error}</p>}
    {leaving && <ConfirmDialog open onClose={() => setLeaving(null)} title={`Disconnect ${leaving.name}?`} description="It loses access right away. You can connect it again later." confirmLabel="Disconnect" onConfirm={() => end(leaving)} />}
  </section>;
}

type Draft = { id: string | null; name: string; homepage: string; redirects: string; secret: boolean };
const blank: Draft = { id: null, name: "", homepage: "", redirects: "", secret: true };

export function OwnApps() {
  const [list, setList] = useState<App[]>([]);
  const [issuer, setIssuer] = useState("");
  const [draft, setDraft] = useState<Draft | null>(null);
  const [fresh, setFresh] = useState<{ id: string; secret: string | null } | null>(null);
  const [leaving, setLeaving] = useState<App | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const load = useCallback(async () => {
    try { const body = z.object({ apps: z.array(app), issuer: z.string() }).parse(await request("/api/oauth/apps", "GET")); setList(body.apps); setIssuer(body.issuer); } catch (failure) { setError(said(failure)); }
  }, []);
  useEffect(() => { void load(); }, [load]);
  const run = async (work: () => Promise<void>) => { setBusy(true); setError(""); try { await work(); await load(); } catch (failure) { setError(said(failure)); } setBusy(false); };
  const save = () => run(async () => {
    const { id, name, homepage, redirects, secret } = draft!;
    const body = await request(id ? `/api/oauth/apps/${id}` : "/api/oauth/apps", id ? "PUT" : "POST", { name, homepage: homepage || null, redirectUris: redirects.split("\n").map((line) => line.trim()).filter(Boolean), secret });
    if (!id) setFresh(z.object({ id: z.string(), secret: z.string().nullable() }).parse(body));
    setDraft(null);
  });
  const renew = (item: App) => run(async () => setFresh({ id: item.id, ...z.object({ secret: z.string() }).parse(await request(`/api/oauth/apps/${item.id}/secret`, "POST", {})) }));
  return <section aria-labelledby="own-apps">
    <h3 id="own-apps" className="text-lg font-bold">Add “Sign in with Mint” to your app</h3>
    <p className="mt-1 mb-3 text-sm text-muted">Mint speaks OAuth 2 and OpenID Connect, so most apps only need these values. <a className="font-semibold text-mint underline" href="/api/v1/docs" target="_blank" rel="noreferrer">Read the guide</a></p>
    <div className={`${card} space-y-4 p-4 sm:p-5`}>
      <CopyField label="Discovery address" value={`${issuer || window.location.origin}/.well-known/openid-configuration`} />
      {fresh && <div role="status" className="space-y-3 rounded-lg bg-mint/10 p-3"><p className="text-sm font-semibold">{fresh.secret ? "Copy the secret now. It won’t be shown again." : "Your app is ready."}</p>
        <CopyField label="Client ID" value={fresh.id} />{fresh.secret && <CopyField label="Client secret" value={fresh.secret} />}</div>}
      {list.length > 0 && <ul className="divide-y divide-line/50">{list.map((item) => <li key={item.id} className="py-3">
        <p className="font-semibold">{item.name} <span className="font-normal text-muted">· {item.members === 1 ? "1 person" : `${item.members} people`}</span></p>
        <p className="font-mono text-xs break-all text-muted select-all">{item.id}</p>
        <div className="-ml-3 mt-1 flex flex-wrap">
          <button type="button" className={`${button} hover:bg-hover`} onClick={() => { setFresh(null); setDraft({ id: item.id, name: item.name, homepage: item.homepage ?? "", redirects: item.redirectUris.join("\n"), secret: item.secret }); }}>Edit</button>
          {item.secret && <button type="button" disabled={busy} className={`${button} hover:bg-hover`} onClick={() => void renew(item)}><KeyRound aria-hidden className="size-4" />New secret</button>}
          <button type="button" className={`${button} text-danger hover:bg-hover`} onClick={() => setLeaving(item)}><Trash2 aria-hidden className="size-4" />Delete</button>
        </div></li>)}</ul>}
      {draft ? <form className="space-y-4" onSubmit={(event) => { event.preventDefault(); void save(); }}>
        <label className="block text-sm font-semibold">App name<input className={field} required maxLength={60} value={draft.name} onChange={(event) => setDraft({ ...draft, name: event.target.value })} placeholder="My dashboard" /></label>
        <label className="block text-sm font-semibold">Website (optional)<input className={field} type="url" value={draft.homepage} onChange={(event) => setDraft({ ...draft, homepage: event.target.value })} placeholder="https://example.com" /></label>
        <label className="block text-sm font-semibold">Return addresses, one per line<textarea className={`${field} font-mono text-xs`} required rows={3} value={draft.redirects} onChange={(event) => setDraft({ ...draft, redirects: event.target.value })} placeholder={"https://example.com/auth/callback\nhttp://localhost:3000/callback"} /></label>
        {!draft.id && <div className="flex items-center justify-between gap-4"><div><p className="text-sm font-semibold">It runs on a server</p><p className="text-xs text-muted">Gives it a secret. Turn this off for phone, desktop and browser-only apps.</p></div>
          <Switch label="It runs on a server" checked={draft.secret} onCheckedChange={(secret) => setDraft({ ...draft, secret })} /></div>}
        <div className="flex gap-2"><button type="submit" disabled={busy} className={`${button} bg-mint text-mint-ink`}>{busy ? "Saving…" : draft.id ? "Save" : "Create app"}</button><button type="button" className={`${button} hover:bg-hover`} onClick={() => setDraft(null)}>Cancel</button></div>
      </form> : <button type="button" className={`${button} bg-elevated hover:bg-hover`} onClick={() => { setFresh(null); setDraft(blank); }}><Plus aria-hidden className="size-5" />New app</button>}
      {error && <p role="alert" className="text-sm text-danger">{error}</p>}
    </div>
    {leaving && <ConfirmDialog open onClose={() => setLeaving(null)} title={`Delete ${leaving.name}?`} description="Everyone who signed in to it with Mint is disconnected." confirmLabel="Delete" onConfirm={() => { const gone = leaving; setLeaving(null); return run(async () => { await request(`/api/oauth/apps/${gone.id}`, "DELETE"); }); }} />}
  </section>;
}
