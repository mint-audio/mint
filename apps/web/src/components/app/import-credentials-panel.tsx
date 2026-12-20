"use client";

import { useCallback, useEffect, useState } from "react";
import { Check, Copy, ExternalLink, Eye, EyeOff, KeyRound, ListChecks, Loader2, ShieldCheck } from "lucide-react";

import { AdminHeader, Badge, focus, ghost, primary, field as fieldBox } from "@/browser/stations-admin/shared";

type Provider = "spotify";
type View = { clientId: string | null; secretHint: string | null; source: "admin" | "environment" | "none"; importRedirectUri: string; linkRedirectUri: string | null };

const COPY: Record<Provider, { name: string; title: string; intro: string; step1: string; step1Hint: string }> = {
  spotify: { name: "Spotify", title: "Imports", intro: "Let members copy their Spotify library into Mint. Each member signs in with Spotify for a single import, and Mint never keeps their Spotify tokens.", step1: "Create the Spotify app", step1Hint: "One-time setup in the Spotify developer dashboard" },
};

/** Admin credentials for a provider's one-time member imports. */
export function ImportCredentialsPanel({ provider }: { provider: Provider }) {
  const copy = COPY[provider];
  const endpoint = `/api/admin/${provider}`;
  const [view, setView] = useState<View | null>(null);
  const [clientId, setClientId] = useState(""), [secret, setSecret] = useState("");
  const [show, setShow] = useState(false), [busy, setBusy] = useState(false), [error, setError] = useState(""), [notice, setNotice] = useState("");

  const load = useCallback(async (signal?: AbortSignal) => {
    try {
      const response = await fetch(endpoint, { cache: "no-store", signal });
      const body = await response.json().catch(() => ({}));
      if (!response.ok) throw new Error(body.error ?? `${copy.name} settings could not load.`);
      setView(body.settings); setClientId(body.settings.clientId ?? ""); setError("");
    } catch (reason) {
      if (!signal?.aborted) setError(reason instanceof Error ? reason.message : `${copy.name} settings could not load.`);
    }
  }, [copy.name, endpoint]);

  useEffect(() => {
    const controller = new AbortController();
    queueMicrotask(() => void load(controller.signal));
    return () => controller.abort();
  }, [load]);

  async function send(method: "POST" | "DELETE") {
    setBusy(true); setError(""); setNotice("");
    try {
      const response = await fetch(endpoint, { method, headers: { "content-type": "application/json" },
        ...(method === "POST" ? { body: JSON.stringify({ clientId: clientId.trim(), ...(secret.trim() ? { clientSecret: secret.trim() } : {}) }) } : {}) });
      const body = await response.json().catch(() => ({}));
      if (!response.ok) throw new Error(body.error ?? `${copy.name} settings could not be saved.`);
      setView(body.settings); setClientId(body.settings.clientId ?? ""); setSecret("");
      setNotice(method === "POST" ? `${copy.name} credentials saved.` : "Saved credentials removed.");
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : `${copy.name} settings could not be saved.`);
    } finally {
      setBusy(false);
    }
  }

  const connected = view?.source === "admin" || view?.source === "environment";
  const ready = connected && !!view?.clientId;

  return <section className="@container mx-auto max-w-5xl pb-16">
    <AdminHeader level={2} icon={KeyRound} title={copy.title} description={copy.intro}>
      <Badge tone={ready ? "action" : "muted"}>{!view ? "Checking…" : ready ? "Ready for imports" : "Not set up"}</Badge>
      {view?.source === "environment" && <Badge>From server environment</Badge>}
      {view?.source === "admin" && view.secretHint && <Badge>Secret ending {view.secretHint}</Badge>}
    </AdminHeader>

    <div role="status" aria-live="polite" className="mt-4 min-h-6 text-sm text-action">{notice}</div>
    {error && <p role="alert" className="mb-4 rounded-xl bg-danger/10 px-4 py-3 text-sm text-danger">{error}</p>}

    <div className="mt-2 grid grid-cols-1 gap-6 @4xl:grid-cols-[1.1fr_1fr]">
      <section className="min-w-0 rounded-2xl border border-line/50 bg-surface/60 p-5 sm:p-6" aria-labelledby={`${provider}-redirect`}>
        <div className="flex items-center gap-3"><span className="grid size-10 place-items-center rounded-xl bg-elevated text-action"><ListChecks className="size-5" aria-hidden /></span>
        <div><h3 id={`${provider}-redirect`} className="text-lg font-bold">1 · {copy.step1}</h3><p className="text-xs text-muted">{copy.step1Hint}</p></div></div>
        <ol className="mt-5 space-y-3 text-sm text-muted">
          <li>Open the <a className="inline-flex min-h-11 items-center gap-1 font-semibold text-fg underline decoration-line underline-offset-4 hover:decoration-fg" href="https://developer.spotify.com/dashboard" target="_blank" rel="noreferrer">Spotify dashboard<ExternalLink className="size-3" aria-hidden /></a> and create an app.</li>
          <li>Paste these as the app&rsquo;s <span className="font-semibold text-fg">Redirect URIs</span>. Spotify needs HTTPS.</li>
        </ol>
        {view && <div className="mt-3 space-y-2">
          <Uri label="Import" value={view.importRedirectUri} />
          {view.linkRedirectUri && <Uri label="Playlist sync" value={view.linkRedirectUri} />}
        </div>}
        <ol start={3} className="mt-3 space-y-3 text-sm text-muted">
          <li>In <span className="font-semibold text-fg">User management</span>, add each member&rsquo;s Spotify email. Apps in development mode allow only a few people.</li>
          <li>Copy the Client ID and Client secret into step 2.</li>
        </ol>
      </section>

      <form className="min-w-0 rounded-2xl border border-line/50 bg-surface/60 p-5 sm:p-6" aria-labelledby={`${provider}-creds`} onSubmit={(event) => { event.preventDefault(); void send("POST"); }}>
        <div className="flex items-center gap-3"><span className="grid size-10 place-items-center rounded-xl bg-elevated text-action"><KeyRound className="size-5" aria-hidden /></span>
          <div><h3 id={`${provider}-creds`} className="text-lg font-bold">2 · Add credentials</h3>
            <p className="text-xs text-muted">{!view ? "Loading…" : view.source === "admin" ? "Using credentials saved here" : view.source === "environment" ? "Using the server environment. Saving here overrides it." : "Not configured yet"}</p></div></div>
        <div className="mt-5 space-y-4">
          <label className="block"><span className="mb-1.5 block text-sm font-semibold">Client ID</span>
            <input className={fieldBox} name={`${provider}-client-id`} autoComplete="off" spellCheck={false} value={clientId} onChange={(event) => setClientId(event.target.value)} /></label>
          <label className="block"><span className="mb-1.5 block text-sm font-semibold">Client secret</span>
            <span className="relative block">
              <input className={`${fieldBox} ${secret ? "pr-12" : ""}`} name={`${provider}-client-secret`} type={show ? "text" : "password"} autoComplete="off" spellCheck={false} value={secret}
                placeholder={view?.secretHint ? `Saved secret ending in ${view.secretHint}` : "Paste your client secret"} onChange={(event) => setSecret(event.target.value)} />
              {secret && <button type="button" aria-label={show ? "Hide secret" : "Show secret"} onClick={() => setShow(!show)} className={`absolute right-0 top-1/2 grid size-11 -translate-y-1/2 place-items-center rounded-full text-muted hover:bg-elevated hover:text-fg ${focus}`}>
                {show ? <EyeOff className="size-4" aria-hidden /> : <Eye className="size-4" aria-hidden />}</button>}
            </span>
            <span className="mt-1.5 flex items-center gap-1.5 text-xs text-muted"><ShieldCheck className="size-3.5" aria-hidden />Stored encrypted. Leave blank to keep the saved secret.</span></label>
        </div>
        <div className="mt-5 flex flex-wrap gap-2">
          <button type="submit" className={primary} disabled={busy || !clientId.trim()}>
            {busy && <Loader2 className="size-4 animate-spin" aria-hidden />}Save</button>
          {view?.source === "admin" && <button type="button" className={ghost} disabled={busy} onClick={() => void send("DELETE")}>Remove saved credentials</button>}
        </div>
      </form>
    </div>
  </section>;
}

function Uri({ label, value }: { label: string; value: string }) {
  const [copied, setCopied] = useState(false);
  return <div className="flex items-center gap-2 rounded-xl bg-bg/60 py-1.5 pl-3 pr-1.5 ring-1 ring-line/60">
    <div className="min-w-0 flex-1"><p className="text-[11px] font-semibold uppercase tracking-wide text-faint">{label}</p>
      <p className="break-all font-mono text-xs text-fg" title={value}>{value}</p></div>
    <button type="button" aria-label={`Copy ${label} redirect URI`} className={`grid size-11 shrink-0 place-items-center rounded-full text-muted hover:bg-elevated hover:text-fg ${focus}`}
      onClick={() => { void navigator.clipboard?.writeText(value).then(() => { setCopied(true); setTimeout(() => setCopied(false), 1600); }); }}>
      {copied ? <Check className="size-4 text-action" aria-hidden /> : <Copy className="size-4" aria-hidden />}</button>
  </div>;
}
