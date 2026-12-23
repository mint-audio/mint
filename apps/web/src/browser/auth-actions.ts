import { browserChangePassword, browserDeleteAccount, browserLogin, browserRequestAccess, type BrowserUser, type FormResult } from "./auth-api";
import { navigate, safeMemberDestination } from "./navigation";

export interface FormState {
  error?: string;
  fieldErrors?: Record<string, string>;
  ok?: boolean;
  confirm?: boolean;
  /** The account is ready, but signing in to it did not work. */
  joined?: boolean;
  /** Kept in memory only, to sign in by itself once approved. */
  waiting?: { email: string; password: string };
  values?: Record<string, string>;
}

const field = (form: FormData, name: string) => String(form.get(name) ?? "");

export function enter(user: BrowserUser, destination: string): FormState {
  window.dispatchEvent(new CustomEvent("mint:authenticated", { detail: user }));
  navigate(destination, true);
  return {};
}

export async function login(_previous: FormState, form: FormData): Promise<FormState> {
  const email = field(form, "email").slice(0, 200);
  try {
    return enter(await browserLogin(email, field(form, "password")), safeMemberDestination(field(form, "next"), window.location.origin));
  } catch (error) {
    return { error: error instanceof Error ? error.message : "Sign-in failed. Try again.", values: { email } };
  }
}

export async function requestAccess(_previous: FormState, form: FormData): Promise<FormState> {
  const values = { name: field(form, "name").slice(0, 500), email: field(form, "email").slice(0, 500), note: field(form, "note").slice(0, 500) };
  const password = field(form, "password"), invite = field(form, "invite");
  let open = false;
  try {
    const result = await browserRequestAccess({
      ...values, password, confirm: field(form, "confirm"), website: field(form, "website"), ...(invite && { invite }), ...(form.get("agree") === "on" && { agree: true }),
    });
    if (!("ok" in result)) return { ...result, values };
    open = !!result.joined;
  } catch {
    return { error: "Account requests are unavailable. Try again later.", values };
  }
  if (!invite && !open) return { waiting: { email: values.email, password } };
  try { return enter(await browserLogin(values.email, password), field(form, "pick") ? `/app/plan?${new URLSearchParams({ pick: field(form, "pick"), every: field(form, "every") })}` : "/app"); }
  catch { return { ok: true, joined: true }; }
}

export const changePassword = (_previous: FormState, form: FormData) => accountChange(() => browserChangePassword({
  current: field(form, "current"), password: field(form, "password"), confirm: field(form, "confirm"),
}));

export const deleteAccount = (_previous: FormState, form: FormData) => accountChange(() => browserDeleteAccount(field(form, "current")));

async function accountChange(change: () => Promise<FormResult>): Promise<FormState> {
  try {
    const result = await change();
    return "ok" in result ? { ok: true } : result;
  } catch {
    return { error: "Couldn't reach Mint. Check your connection and try again." };
  }
}
