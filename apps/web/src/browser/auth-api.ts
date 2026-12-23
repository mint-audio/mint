import { setFeatures } from "@mint/client/features";
import * as z from "zod";
import { setSources } from "@mint/client/plugins";

const userSchema = z.object({
  id: z.uuid(),
  name: z.string().min(1).max(80),
  email: z.string().min(1).max(200),
  role: z.enum(["user", "admin"]),
  status: z.literal("active"),
});
const sessionSchema = z.object({ user: userSchema });
const successSchema = z.object({ ok: z.literal(true) });
export type BrowserUser = z.infer<typeof userSchema>;

type FieldErrors = Partial<Record<"current" | "name" | "email" | "password" | "confirm" | "note" | "website" | "agree", string>>;
export type FormResult = { ok: true; /** The account is open at once. */ joined?: boolean } | { error?: string; fieldErrors?: FieldErrors; /** Whoever has no password proves at Stem that it’s them. */ confirm?: boolean };

function errorText(body: unknown, fallback: string) {
  const result = z.object({ error: z.string().min(1).max(500) }).safeParse(body);
  return result.success ? result.data.error : fallback;
}

async function json(response: Response): Promise<unknown> {
  if (!response.headers.get("content-type")?.toLowerCase().includes("application/json")) return null;
  return response.json().catch(() => null);
}

async function request(path: string, data?: unknown, fetcher: typeof fetch = fetch) {
  return fetcher(path, {
    method: data === undefined ? "GET" : "POST",
    credentials: "same-origin",
    // CORS mode retains Origin when WebKit suppresses referrers.
    mode: "cors",
    cache: "no-store",
    redirect: "error",
    signal: AbortSignal.timeout(30_000),
    ...(data === undefined ? {} : { headers: { "content-type": "application/json" }, body: JSON.stringify(data) }),
  });
}

export async function browserSession(fetcher: typeof fetch = fetch): Promise<BrowserUser | null> {
  const response = await request("/api/browser-auth/session", undefined, fetcher);
  if (response.status === 401) return null;
  const body = await json(response);
  if (!response.ok) throw new Error(errorText(body, "Sign-in is unavailable. Try again later."));
  const result = sessionSchema.safeParse(body);
  if (!result.success) throw new Error("Your session could not be verified. Try again.");
  setSources(body); setFeatures(body);
  return result.data.user;
}

export async function browserLogin(email: string, password: string, fetcher: typeof fetch = fetch): Promise<BrowserUser> {
  const response = await request("/api/browser-auth/login", { email, password }, fetcher);
  const body = await json(response);
  if (!response.ok) throw Object.assign(new Error(errorText(body, "Sign-in failed. Try again.")), { status: response.status });
  const result = sessionSchema.safeParse(body);
  if (!result.success) throw new Error("Sign-in could not be confirmed. Try again.");
  const user = await browserSession(fetcher);
  if (!user || user.id !== result.data.user.id) throw new Error("Sign-in could not be confirmed. Check that cookies are enabled and try again.");
  return user;
}

/** Ends the member's sessions on every other phone and browser. */
export async function browserSignOutOthers(): Promise<void> {
  const response = await request("/api/browser-auth/sign-out-others", {});
  const body = await json(response);
  if (response.status === 401) window.dispatchEvent(new Event("mint:session-expired"));
  if (!response.ok) throw new Error(errorText(body, "Your other devices could not be signed out. Try again."));
  if (!successSchema.safeParse(body).success) throw new Error("Sign-out could not be confirmed. Try again.");
}

export async function browserLogout(fetcher: typeof fetch = fetch): Promise<void> {
  const response = await request("/api/browser-auth/logout", {}, fetcher);
  const body = await json(response);
  if (!response.ok) throw new Error(errorText(body, "Sign-out failed. Try again."));
  if (!successSchema.safeParse(body).success) throw new Error("Sign-out could not be confirmed. Try again.");
}

export async function browserRequestAccess(
  data: { name: string; email: string; password: string; confirm: string; note: string; website: string; invite?: string; agree?: boolean },
  fetcher: typeof fetch = fetch,
): Promise<FormResult> {
  const response = await request("/api/browser-auth/request-access", data, fetcher);
  const joined = response.ok && (await response.clone().json().catch(() => null) as { joined?: boolean } | null)?.joined === true;
  const result = await formResult(response, "Account requests are unavailable. Try again later.");
  return joined && "ok" in result ? { ok: true, joined } : result;
}

/** Changes the signed-in member's password. The server ends their other sessions. */
export async function browserChangePassword(
  data: { current: string; password: string; confirm: string }, fetcher: typeof fetch = fetch,
): Promise<FormResult> {
  return accountForm("/api/browser-auth/password", data, "Your password could not be changed. Try again.", fetcher);
}

/** The member's likes, playlists and plays as a file. */
export async function browserExport(): Promise<Blob> {
  const response = await request("/api/music/export");
  if (response.status === 401) window.dispatchEvent(new Event("mint:session-expired"));
  if (!response.ok || !response.headers.get("content-type")?.startsWith("text/csv")) {
    throw new Error(errorText(await json(response), "Your data could not be saved. Try again."));
  }
  return response.blob();
}

/** Deletes the signed-in member's account for good. */
export async function browserDeleteAccount(current: string, fetcher: typeof fetch = fetch): Promise<FormResult> {
  return accountForm("/api/browser-auth/delete-account", { current }, "Your account could not be deleted. Try again.", fetcher);
}

async function accountForm(path: string, data: object, fallback: string, fetcher: typeof fetch) {
  const response = await request(path, data, fetcher);
  if (response.status === 401 && typeof window !== "undefined") window.dispatchEvent(new Event("mint:session-expired"));
  return formResult(response, fallback);
}

async function formResult(response: Response, fallback: string): Promise<FormResult> {
  const body = await json(response);
  if (response.ok && successSchema.safeParse(body).success) return { ok: true };
  const errors = z.object({
    fieldErrors: z.object({
      current: z.string().max(500).optional(),
      name: z.string().max(500).optional(), email: z.string().max(500).optional(),
      password: z.string().max(500).optional(), confirm: z.string().max(500).optional(),
      agree: z.string().max(500).optional(), note: z.string().max(500).optional(), website: z.string().max(500).optional(),
    }).optional(),
    error: z.string().min(1).max(500).optional(),
    confirm: z.boolean().optional(),
  }).safeParse(body);
  if (errors.success && (errors.data.error || errors.data.fieldErrors)) return errors.data;
  return { error: fallback };
}
