import { useCallback, useEffect, useState } from "react";
import { Check, Copy, Trash2 } from "lucide-react";
import * as z from "zod";

const token = z.object({
  id: z.string().uuid(), name: z.string(), hint: z.string(), readOnly: z.boolean(),
  createdAt: z.string(), lastUsedAt: z.string().nullable(),
});
const created = token.extend({ token: z.string().regex(/^mnt_[0-9a-f]{64}$/) });
const errorBody = z.object({ error: z.string().min(1).max(500) });

type AccessToken = z.infer<typeof token>;

export async function request(path: string, method: "GET" | "POST" | "PUT" | "DELETE", data?: object): Promise<unknown> {
  const response = await fetch(path, {
    method, credentials: "same-origin", mode: "cors", cache: "no-store", redirect: "error",
    signal: AbortSignal.timeout(30_000),
    ...(method === "GET" ? {} : { headers: { "content-type": "application/json" }, body: JSON.stringify(data ?? {}) }),
  });
  if (response.status === 401 && typeof window !== "undefined") window.dispatchEvent(new Event("mint:session-expired"));
  const body: unknown = response.headers.get("content-type")?.toLowerCase().includes("application/json")
    ? await response.json().catch(() => null) : null;
  if (!response.ok) {
    const error = errorBody.safeParse(body);
    throw new Error(error.success ? error.data.error : `Request failed (${response.status}).`);
  }
  return body;
}

const card = "rounded-xl border border-line/50 bg-bg/50";
const button = "inline-flex min-h-11 items-center justify-center gap-2 rounded-full px-4 text-sm font-semibold focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-action disabled:opacity-40";

export function CopyField({ label, value }: { label: string; value: string }) {
  const [copied, setCopied] = useState(false);
  const copy = async () => {
    try { await navigator.clipboard.writeText(value); setCopied(true); window.setTimeout(() => setCopied(false), 2000); }
    catch { /* clipboard unavailable; the value stays selectable */ }
  };
  return <div>
    <div className="flex items-center justify-between gap-2">
      <span className="text-xs font-semibold uppercase tracking-wide text-muted">{label}</span>
      <button type="button" onClick={() => void copy()} className="inline-flex min-h-9 items-center gap-1.5 rounded-full px-2 text-xs font-semibold text-muted hover:text-fg">
        {copied ? <Check className="size-4" aria-hidden /> : <Copy className="size-4" aria-hidden />}{copied ? "Copied" : "Copy"}
      </button>
    </div>
    <pre className="mt-1 overflow-x-auto rounded-lg bg-elevated p-3 text-xs select-all">{value}</pre>
  </div>;
}

export function AgentAccessSettings() {
  const [tokens, setTokens] = useState<AccessToken[] | null>(null);
  const [name, setName] = useState("");
  const [readOnly, setReadOnly] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [fresh, setFresh] = useState<z.infer<typeof created> | null>(null);
  const endpoint = `${window.location.origin}/mcp`;

  const load = useCallback(async () => {
    try {
      const result = z.object({ tokens: z.array(token) }).safeParse(await request("/api/mcp/tokens", "GET"));
      if (!result.success) throw new Error("Access tokens returned an invalid response.");
      setTokens(result.data.tokens);
    } catch (failure) { setError(failure instanceof Error ? failure.message : "Access tokens could not be loaded."); }
  }, []);
  useEffect(() => { void load(); }, [load]);

  const create = async () => {
    setBusy(true); setError("");
    try {
      const result = created.safeParse(await request("/api/mcp/tokens", "POST", { name: name.trim(), readOnly }));
      if (!result.success) throw new Error("The new token could not be verified. Try again.");
      setFresh(result.data); setName(""); setReadOnly(false);
      await load();
    } catch (failure) { setError(failure instanceof Error ? failure.message : "The token could not be created."); }
    setBusy(false);
  };
  const revoke = async (item: AccessToken) => {
    if (!window.confirm(`Revoke “${item.name}”? Agents using it lose access immediately.`)) return;
    setError("");
    try { await request(`/api/mcp/tokens/${item.id}`, "DELETE"); if (fresh?.id === item.id) setFresh(null); await load(); }
    catch (failure) { setError(failure instanceof Error ? failure.message : "The token could not be revoked."); }
  };

  const config = JSON.stringify({ mcpServers: { mint: { type: "http", url: endpoint, headers: { Authorization: `Bearer ${fresh?.token ?? "<your token>"}` } } } }, null, 2);

  return <div className="space-y-4">
    <div className={`${card} space-y-3 p-4 sm:p-5`}>
      <CopyField label="Server URL" value={endpoint} />
      <CopyField label="Developer API base URL" value={`${window.location.origin}/api/v1`} />
      <p className="text-sm text-dim">The same tokens work for the REST API. <a className="font-semibold text-mint underline" href="/api/v1/docs" target="_blank" rel="noreferrer">Open the API reference</a></p>
      <form className="flex flex-wrap items-end gap-3" onSubmit={(event) => { event.preventDefault(); void create(); }}>
        <label className="min-w-48 flex-1 text-sm font-semibold">Token name
          <input value={name} onChange={(event) => setName(event.target.value)} maxLength={60} required placeholder="Claude Desktop"
            className="mt-1 block min-h-11 w-full rounded-lg border border-line/60 bg-elevated px-3 font-normal" />
        </label>
        <label className="flex min-h-11 items-center gap-2 text-sm">
          <input type="checkbox" checked={readOnly} onChange={(event) => setReadOnly(event.target.checked)} className="size-4" />Read-only
        </label>
        <button type="submit" disabled={busy || !name.trim()} className={`${button} bg-mint text-mint-ink`}>{busy ? "Creating…" : "Create token"}</button>
      </form>
    </div>
    {fresh && <div className={`${card} space-y-3 p-4 sm:p-5`} role="status">
      <p className="text-sm font-semibold">Copy your token now — it won’t be shown again.</p>
      <CopyField label="Access token" value={fresh.token} />
      <CopyField label="Client configuration" value={config} />
    </div>}
    {error && <p role="alert" className="text-sm text-danger">{error}</p>}
    <ul className={`${card} divide-y divide-line/50 overflow-hidden`} aria-label="Access tokens">
      {tokens === null ? <li className="p-4 text-sm text-muted">Loading…</li>
        : tokens.length === 0 ? <li className="p-4 text-sm text-muted">No access tokens yet.</li>
        : tokens.map((item) => <li key={item.id} className="flex items-center gap-3 px-4 py-3 sm:px-5">
          <div className="min-w-0 flex-1">
            <p className="truncate font-semibold">{item.name} <span className="font-normal text-muted">…{item.hint}</span></p>
            <p className="text-xs text-muted">
              {item.readOnly ? "Read-only · " : ""}Created {new Date(item.createdAt).toLocaleDateString()} ·{" "}
              {item.lastUsedAt ? `used ${new Date(item.lastUsedAt).toLocaleString()}` : "never used"}
            </p>
          </div>
          <button type="button" onClick={() => void revoke(item)} aria-label={`Revoke ${item.name}`} className={`${button} px-3 text-danger`}>
            <Trash2 className="size-5" aria-hidden />
          </button>
        </li>)}
    </ul>
  </div>;
}
