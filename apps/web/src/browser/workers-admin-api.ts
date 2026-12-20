export type Kinds = { acquisition: boolean; analysis: boolean };
export type CurrentJob = { kind: "acquisition" | "analysis"; jobId: string; title: string; artist: string; phase: string; progress: number | null; startedAt: string | null };
/** A plugin on a volunteer's computer that may help. */
export type WorkerPlugin = { id: string; name: string; version: string; ready: boolean; /** Why it can't work now. */ trouble: string | null };
/** Since this one, the volunteer's program brings its own plugins. */
export const PLUGINS_SINCE = 3;
export type WorkerView = {
  id: string; name: string; status: "pending" | "active" | "disabled"; online: boolean; lastSeenAt: string | null; createdAt: string | null;
  version: string | null; os: string | null; arch: string | null; hostname: string | null; tokenHint: string;
  kinds: Kinds; capabilities: (Kinds & { concurrency: number }) | null; /** How the program talks with Mint. */ protocol: number; plugins: WorkerPlugin[];
  activeJobs: number; current: CurrentJob[];
  stats: { acquisitionDone: number; acquisitionFailed: number; bytes: number; analysisDone: number; analysisFailed: number; avgAnalysisMs: number };
  lastError: string | null;
};
export type WorkersOverview = {
  workers: WorkerView[];
  summary: { total: number; online: number; activeJobs: number; acquisitionDone: number; analysisDone: number; bytes: number };
  pool: { acquisition: { open: number; claimed: number }; analysis: { pending: number; running: number }; eligibleOnlineAcquisition: number };
  settings: { acquisition: boolean; analysis: boolean; pickupSeconds: number };
  serverVersion: string; latestWorkerVersion: string | null;
};
export type Invite = { token: string; inviteCode: string; commands: { unix: string; windows: string; docker: string }; downloads: Record<string, string> };
export type WorkerWithInvite = { worker: WorkerView; invite: Invite | null };

export class WorkersApiError extends Error {
  constructor(message: string, readonly status: number) { super(message); }
}

const rec = (value: unknown): Record<string, unknown> => value && typeof value === "object" ? value as Record<string, unknown> : {};
const num = (value: unknown, fallback = 0) => typeof value === "number" && Number.isFinite(value) ? value : fallback;
const str = (value: unknown): string | null => typeof value === "string" && value ? value : null;
const bool = (value: unknown, fallback = false) => typeof value === "boolean" ? value : fallback;

export function normalizeWorker(raw: unknown): WorkerView {
  const w = rec(raw), kinds = rec(w.kinds), stats = rec(w.stats), caps = w.capabilities ? rec(w.capabilities) : null;
  const status = w.status === "disabled" || w.status === "pending" ? w.status : "active";
  return {
    id: str(w.id) ?? "", name: str(w.name) ?? "Unnamed worker", status, online: bool(w.online),
    lastSeenAt: str(w.lastSeenAt), createdAt: str(w.createdAt), version: str(w.version), os: str(w.os), arch: str(w.arch),
    hostname: str(w.hostname), tokenHint: str(w.tokenHint) ?? "",
    kinds: { acquisition: bool(kinds.acquisition, true), analysis: bool(kinds.analysis, true) },
    capabilities: caps ? { acquisition: bool(caps.acquisition), analysis: bool(caps.analysis), concurrency: num(caps.concurrency, 1) } : null,
    protocol: num(w.protocol, 2),
    plugins: (Array.isArray(w.plugins) ? w.plugins : []).slice(0, 50).flatMap((item) => {
      const plugin = rec(item), id = str(plugin.id);
      return id ? [{ id, name: str(plugin.name) ?? id, version: str(plugin.version) ?? "", ready: bool(plugin.ready), trouble: str(plugin.trouble) }] : [];
    }),
    activeJobs: num(w.activeJobs),
    current: (Array.isArray(w.current) ? w.current : []).slice(0, 10).map((item) => {
      const job = rec(item);
      return { kind: job.kind === "analysis" ? "analysis" as const : "acquisition" as const, jobId: str(job.jobId) ?? "",
        title: str(job.title) ?? "Untitled", artist: str(job.artist) ?? "", phase: str(job.phase) ?? "",
        progress: typeof job.progress === "number" ? job.progress : null, startedAt: str(job.startedAt) };
    }),
    stats: { acquisitionDone: num(stats.acquisitionDone), acquisitionFailed: num(stats.acquisitionFailed), bytes: num(stats.bytes),
      analysisDone: num(stats.analysisDone), analysisFailed: num(stats.analysisFailed), avgAnalysisMs: num(stats.avgAnalysisMs) },
    lastError: str(w.lastError),
  };
}

export function normalizeOverview(raw: unknown): WorkersOverview {
  const o = rec(raw), s = rec(o.summary), p = rec(o.pool), pa = rec(p.acquisition), pn = rec(p.analysis), set = rec(o.settings);
  const workers = (Array.isArray(o.workers) ? o.workers : []).map(normalizeWorker);
  return {
    workers,
    summary: { total: num(s.total, workers.length), online: num(s.online), activeJobs: num(s.activeJobs), acquisitionDone: num(s.acquisitionDone),
      analysisDone: num(s.analysisDone), bytes: num(s.bytes) },
    pool: { acquisition: { open: num(pa.open), claimed: num(pa.claimed) }, analysis: { pending: num(pn.pending), running: num(pn.running) },
      eligibleOnlineAcquisition: num(p.eligibleOnlineAcquisition) },
    settings: { acquisition: bool(set.acquisition, true), analysis: bool(set.analysis, true), pickupSeconds: num(set.pickupSeconds) },
    serverVersion: str(o.serverVersion) ?? "", latestWorkerVersion: str(o.latestWorkerVersion),
  };
}

function normalizeInvite(raw: unknown): Invite | null {
  const o = rec(raw), c = rec(o.commands), token = str(o.token), inviteCode = str(o.inviteCode);
  if (!token && !inviteCode) return null;
  const downloads: Record<string, string> = {};
  for (const [key, value] of Object.entries(rec(o.downloads))) if (typeof value === "string") downloads[key] = value;
  return { token: token ?? "", inviteCode: inviteCode ?? "", downloads,
    commands: { unix: str(c.unix) ?? "", windows: str(c.windows) ?? "", docker: str(c.docker) ?? "" } };
}

async function request(path: string, method: string, body?: object, fetcher: typeof fetch = fetch): Promise<unknown> {
  let response: Response;
  try {
    response = await fetcher(path, {
      method, credentials: "same-origin", mode: "cors", cache: "no-store", redirect: "error", signal: AbortSignal.timeout(15_000),
      ...(body ? { headers: { "content-type": "application/json" }, body: JSON.stringify(body) } : {}),
    });
  } catch { throw new WorkersApiError("Could not reach the server. Check your connection and try again.", 0); }
  const value: unknown = response.headers.get("content-type")?.toLowerCase().includes("application/json")
    ? await response.json().catch(() => null) : null;
  if (!response.ok) {
    const message = str(rec(value).error);
    throw new WorkersApiError(response.status === 404 || response.status === 501
      ? "Volunteer workers aren’t available on this server yet. Update Mint and try again."
      : message ?? `The request failed (${response.status}).`, response.status);
  }
  return value;
}

export const fetchWorkers = async (fetcher?: typeof fetch) => normalizeOverview(await request("/api/admin/workers", "GET", undefined, fetcher));

export async function createWorker(name: string, kinds: Kinds, fetcher?: typeof fetch): Promise<WorkerWithInvite> {
  const out = await request("/api/admin/workers", "POST", { name, kinds, serverUrl: window.location.origin }, fetcher);
  return { worker: normalizeWorker(rec(out).worker), invite: normalizeInvite(out) };
}

export type WorkerPatch = { name?: string; status?: "active" | "disabled"; kinds?: Kinds; rotateToken?: true };
export async function patchWorker(id: string, patch: WorkerPatch, fetcher?: typeof fetch): Promise<WorkerWithInvite> {
  const body = { ...patch, ...(patch.rotateToken ? { serverUrl: window.location.origin } : {}) };
  const out = await request(`/api/admin/workers/${encodeURIComponent(id)}`, "PATCH", body, fetcher);
  return { worker: normalizeWorker(rec(out).worker), invite: normalizeInvite(out) };
}

export const deleteWorker = async (id: string, fetcher?: typeof fetch) => { await request(`/api/admin/workers/${encodeURIComponent(id)}`, "DELETE", undefined, fetcher); };
export const saveWorkerSettings = async (patch: { acquisition?: boolean; analysis?: boolean }, fetcher?: typeof fetch) => { await request("/api/admin/workers/settings", "POST", patch, fetcher); };
