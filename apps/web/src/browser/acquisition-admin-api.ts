import * as z from "zod";

const uuid = z.string().uuid();
const job = z.object({
  trackId: uuid, title: z.string().max(600), artist: z.string().max(600),
  state: z.enum(["queued", "running", "complete", "failed", "cancelled"]),
  attempts: z.number().int().min(0).max(1000), updatedAt: z.string().datetime({ offset: true }),
  retryAllowed: z.boolean(), reason: z.string().max(600).nullish(), retryAt: z.string().datetime({ offset: true }).nullish(),
});
const page = z.object({ jobs: z.array(job).max(50), nextCursor: z.string().max(100).nullable() });
export type AcquisitionJob = z.infer<typeof job>;
export type AcquisitionPage = z.infer<typeof page>;
export type AcquisitionFilter = "all" | AcquisitionJob["state"];

async function request(path: string, fetcher: typeof fetch, body?: object): Promise<unknown> {
  const response = await fetcher(path, {
    method: body ? "POST" : "GET", credentials: "same-origin", mode: "cors", cache: "no-store",
    redirect: "error", signal: AbortSignal.timeout(15_000),
    ...(body ? { headers: { "content-type": "application/json" }, body: JSON.stringify(body) } : {}),
  });
  const value: unknown = response.headers.get("content-type")?.toLowerCase().includes("application/json")
    ? await response.json().catch(() => null) : null;
  if (!response.ok) {
    const parsed = z.object({ error: z.string().min(1).max(500) }).safeParse(value);
    throw new Error(parsed.success ? parsed.data.error : `Jobs request failed (${response.status}).`);
  }
  return value;
}

export async function fetchAcquisitionJobs(filter: AcquisitionFilter, cursor: string | null, fetcher: typeof fetch = fetch) {
  const query = new URLSearchParams();
  if (filter !== "all") query.set("state", filter);
  if (cursor) query.set("cursor", cursor);
  const parsed = page.safeParse(await request(`/api/admin/acquisition-jobs${query.size ? `?${query}` : ""}`, fetcher));
  if (!parsed.success) throw new Error("Jobs returned an invalid response.");
  return parsed.data;
}

export async function retryAcquisitionJob(item: AcquisitionJob, fetcher: typeof fetch = fetch) {
  if (!job.safeParse(item).success || !item.retryAllowed || item.state !== "failed") throw new Error("This job cannot be retried.");
  const result = await request(`/api/admin/acquisition-jobs/${encodeURIComponent(item.trackId)}/retry`, fetcher, { updatedAt: item.updatedAt });
  if (!z.object({ queued: z.literal(true) }).safeParse(result).success) throw new Error("The retry could not be confirmed.");
}

/** Queues every failed job again and says how many there were. */
export async function retryFailedJobs(fetcher: typeof fetch = fetch) {
  const result = z.object({ queued: z.number().int().min(0) }).safeParse(await request("/api/admin/acquisition-jobs/retry-failed", fetcher, {}));
  if (!result.success) throw new Error("The retry could not be confirmed.");
  return result.data.queued;
}
