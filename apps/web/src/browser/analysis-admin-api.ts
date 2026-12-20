import * as z from "zod";

const count = z.number().int().nonnegative().safe();
const uuid = z.string().regex(/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i);
export const analysisControlsSchema = z.object({
  enabled: z.boolean(), paused: z.boolean(),
  executionMode: z.enum(["remote-only", "prefer-remote", "hybrid"]),
  concurrency: z.number().int().min(1).max(4),
  maxDurationSec: z.number().int().min(10).max(7200),
  timeoutSec: z.number().int().min(10).max(900),
  intervalSec: z.number().int().min(5).max(3600),
  startHourUtc: z.number().int().min(0).max(23),
  endHourUtc: z.number().int().min(0).max(24),
});
const backfill = z.object({
  mode: z.enum(["missing", "upgrade-v1", "all"]), status: z.enum(["queuing", "queued", "cancelled"]),
  total: count, scanned: count, queued: count,
});
const diagnostics = z.object({
  version: count, total: count, covered: count, v2Covered: count, v1Covered: count,
  statuses: z.object({ pending: count.optional(), running: count.optional(), complete: count.optional(), failed: count.optional(), cancelled: count.optional() }),
  controls: analysisControlsSchema,
  workers: z.array(z.object({
    id: z.string().max(80), mode: z.string(), online: z.boolean(),
    error: z.string().nullable(), lastError: z.string().nullable(),
    completedCount: count, failedCount: count, avgDurationMs: count.nullable(),
    activeTrackId: uuid.nullable(), engineVersion: z.string().optional(), capabilities: z.array(z.string()).optional(),
  })).max(20),
  recent: z.array(z.object({
    trackId: uuid, title: z.string(), artist: z.string(),
    status: z.enum(["pending", "running", "complete", "failed", "cancelled"]),
    attempts: count, version: count, updatedAt: z.string(), error: z.string().nullable(),
  })).max(50),
  backfill: backfill.nullable(), notes: z.array(z.string()).max(20),
});

export type AnalysisControls = z.infer<typeof analysisControlsSchema>;
export type AnalysisDiagnostics = z.infer<typeof diagnostics>;
export type AnalysisChange =
  | { action: "settings"; controls: AnalysisControls }
  | { action: "process-all" | "upgrade-v1" | "reprocess-all" | "retry-failed" | "cancel-all" }
  | { action: "retry" | "cancel"; trackId: string };

async function request(path: string, data: object | undefined, fetcher: typeof fetch): Promise<unknown> {
  const response = await fetcher(path, {
    method: data ? "POST" : "GET", credentials: "same-origin", mode: "cors",
    cache: "no-store", redirect: "error", signal: AbortSignal.timeout(30_000),
    ...(data ? { headers: { "content-type": "application/json" }, body: JSON.stringify(data) } : {}),
  });
  const body: unknown = response.headers.get("content-type")?.toLowerCase().includes("application/json")
    ? await response.json().catch(() => null) : null;
  if (!response.ok) {
    const parsed = z.object({ error: z.string().min(1).max(500) }).safeParse(body);
    throw new Error(parsed.success ? parsed.data.error : `Analysis request failed (${response.status}).`);
  }
  return body;
}

export async function fetchAnalysisDiagnostics(fetcher: typeof fetch = fetch) {
  const parsed = diagnostics.safeParse(await request("/api/player/analysis", undefined, fetcher));
  if (!parsed.success) throw new Error("Analysis diagnostics returned an invalid response.");
  return parsed.data;
}

export async function changeAnalysis(change: AnalysisChange, fetcher: typeof fetch = fetch): Promise<string> {
  let path = "/api/player/analysis";
  let body: object = change;
  if ("trackId" in change) {
    if (!uuid.safeParse(change.trackId).success) throw new Error("Invalid track ID.");
    path += `/${encodeURIComponent(change.trackId)}`;
    body = { action: change.action };
  }
  if (change.action === "settings" && !analysisControlsSchema.safeParse(change.controls).success) {
    throw new Error("Check the resource control values.");
  }
  const response = await request(path, body, fetcher);
  if (change.action === "settings") {
    if (!z.object({ controls: analysisControlsSchema }).safeParse(response).success) throw new Error("Analysis change could not be confirmed.");
    return "Resource controls saved.";
  }
  if (change.action === "process-all" || change.action === "upgrade-v1" || change.action === "reprocess-all") {
    const result = z.object({ backfill }).safeParse(response);
    const mode = change.action === "process-all" ? "missing" : change.action === "reprocess-all" ? "all" : "upgrade-v1";
    if (!result.success || result.data.backfill.mode !== mode) throw new Error("Analysis change could not be confirmed.");
    return "Library scan started. Queueing and processing are separate.";
  }
  if (change.action === "cancel-all" || change.action === "cancel") {
    const result = z.object({ cancelled: count }).safeParse(response);
    if (!result.success) throw new Error("Analysis change could not be confirmed.");
    return `${result.data.cancelled} analysis jobs cancelled.`;
  }
  const result = z.object({ queued: count }).safeParse(response);
  if (!result.success) throw new Error("Analysis change could not be confirmed.");
  return `${result.data.queued} analysis jobs queued.`;
}
