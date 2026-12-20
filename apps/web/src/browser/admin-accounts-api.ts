import * as z from "zod";

const uuid = z.string().regex(/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i);
const accountSchema = z.object({
  id: uuid,
  name: z.string(),
  email: z.string(),
  role: z.enum(["user", "admin"]),
  status: z.enum(["pending", "active", "disabled", "denied"]),
  requestNote: z.string().nullable(),
  createdAt: z.string(),
  approvedAt: z.string().nullable(),
  approvedBy: uuid.nullable(),
  /** Missing on a server from before this could be set. */
  cleanOnly: z.boolean().optional(),
});
const pageSchema = z.object({
  users: z.array(accountSchema).max(50),
  nextCursor: uuid.nullable(),
  pending: z.number().int().nonnegative().safe(),
});
const successSchema = z.object({ ok: z.literal(true) });
const errorSchema = z.object({ error: z.string().min(1).max(500) });

export type AdminAccount = z.infer<typeof accountSchema>;
export type AccountFilter = "pending" | "active" | "disabled" | "denied";
export type AccountChange =
  | { kind: "decision"; approve: boolean }
  | { kind: "status"; status: "active" | "disabled" }
  | { kind: "role"; role: "user" | "admin" }
  | { kind: "clean"; only: boolean }
  | { kind: "delete" };

async function request(path: string, data: object | undefined, fetcher: typeof fetch) {
  const response = await fetcher(path, {
    method: data ? "POST" : "GET",
    credentials: "same-origin",
    mode: "cors",
    cache: "no-store",
    redirect: "error",
    signal: AbortSignal.timeout(30_000),
    ...(data ? { headers: { "content-type": "application/json" }, body: JSON.stringify(data) } : {}),
  });
  const body: unknown = response.headers.get("content-type")?.toLowerCase().includes("application/json")
    ? await response.json().catch(() => null) : null;
  if (!response.ok) {
    const error = errorSchema.safeParse(body);
    throw new Error(error.success ? error.data.error : `Account request failed (${response.status}).`);
  }
  return body;
}

export async function listAdminAccounts(filter: AccountFilter, cursor: string | null, fetcher: typeof fetch = fetch) {
  const query = new URLSearchParams({ status: filter, limit: "50" });
  if (cursor) query.set("cursor", cursor);
  const result = pageSchema.safeParse(await request(`/api/admin/accounts?${query}`, undefined, fetcher));
  if (!result.success || result.data.users.some((user) => user.status !== filter)
    || (result.data.nextCursor !== null && (result.data.users.length === 0
      || result.data.nextCursor !== result.data.users[result.data.users.length - 1]?.id
      || result.data.nextCursor === cursor))) {
    throw new Error("The account list returned an invalid response.");
  }
  return result.data;
}

export async function changeAdminAccount(id: string, change: AccountChange, fetcher: typeof fetch = fetch) {
  if (!uuid.safeParse(id).success) throw new Error("Invalid account ID.");
  const { kind, ...data } = change;
  const body = await request(`/api/admin/accounts/${encodeURIComponent(id)}/${kind}`, data, fetcher);
  if (!successSchema.safeParse(body).success) throw new Error("The account change could not be confirmed.");
}

/** Returns the secret of a new invite, which the server never shows again. */
export async function createInvite(fetcher: typeof fetch = fetch) {
  const result = z.object({ invite: z.string().regex(/^[\w-]{43}$/) }).safeParse(await request("/api/admin/invites", {}, fetcher));
  if (!result.success) throw new Error("The invite could not be shown. Try again.");
  return result.data.invite;
}

/** Stops every invite that has not been used yet. */
export async function cancelInvites(fetcher: typeof fetch = fetch) {
  if (!successSchema.safeParse(await request("/api/admin/invites/cancel", {}, fetcher)).success) {
    throw new Error("The invites could not be cancelled. Try again.");
  }
}

/** Returns the member's new temporary password, which the server never shows again. */
export async function resetAdminAccountPassword(id: string, fetcher: typeof fetch = fetch) {
  if (!uuid.safeParse(id).success) throw new Error("Invalid account ID.");
  const result = z.object({ password: z.string().min(10).max(200) })
    .safeParse(await request(`/api/admin/accounts/${encodeURIComponent(id)}/reset-password`, {}, fetcher));
  if (!result.success) throw new Error("The new password could not be shown. Reset it again.");
  return result.data.password;
}
