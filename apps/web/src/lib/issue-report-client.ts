import * as z from "zod";
import type { IssueReportInput } from "./issue-report-model";

const created = z.object({ id: z.uuid(), createdAt: z.iso.datetime() });
const failure = z.object({ error: z.string().min(1).max(500) });

export async function submitIssueReport(input: IssueReportInput, fetcher: typeof fetch = fetch): Promise<void> {
  const response = await fetcher("/api/issue-reports", {
    method: "POST",
    credentials: "same-origin",
    mode: "cors",
    cache: "no-store",
    redirect: "error",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(input),
  });
  const body: unknown = response.headers.get("content-type")?.toLowerCase().includes("application/json")
    ? await response.json().catch(() => null) : null;
  if (!response.ok) {
    if (response.status === 404) throw new Error("Issue reporting is not available on this server yet.");
    const message = failure.safeParse(body);
    throw new Error(message.success ? message.data.error : "Your report couldn't be sent. Try again in a moment.");
  }
  if (!created.safeParse(body).success) throw new Error("Your report could not be confirmed. Try again.");
}
