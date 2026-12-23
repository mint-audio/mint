// Signing in through Stem, a server that speaks OpenID Connect. Nothing of it shows on a Mint that isn't connected with one.
import { useActionState, useEffect, useState, type ReactNode } from "react";
import { CheckCircle2, ChevronRight, Link2, Waypoints } from "lucide-react";
import clsx from "clsx";
import * as z from "zod";
import { readInvite } from "@mint/client/joining";
import { toAgree } from "@mint/client/billing";
import { Field, SubmitButton } from "@/components/form";
import { Switch } from "@/components/ui/interactive";
import { browserSession } from "./auth-api";
import { enter } from "./auth-actions";
import { Terms } from "./billing";
import { LoginForm } from "./login-form";
import { navigate, safeMemberDestination, useSearchParams } from "./navigation";
import { usePublicHome } from "./public-home";

const shape = z.object({
  connected: z.literal(true),
  /** Somebody came back from Stem whom no account here belongs to. `open`: they may join without asking. `asked`: they asked before, and only an invite gets them further. */
  waiting: z.object({ name: z.string(), email: z.string(), open: z.boolean(), asked: z.boolean() }).nullable(),
  me: z.object({ linked: z.boolean(), password: z.boolean(), address: z.string() }).nullable(),
  /** Whether people from Stem may join without asking. Only administrators see it. */
  join: z.boolean().nullable(),
});
export type StemState = z.infer<typeof shape>;

/** Null: not connected, or that isn't known. */
export function readStem(body: unknown): StemState | null {
  const result = shape.safeParse(body);
  return result.success ? result.data : null;
}

async function ask(path: string, data?: object): Promise<Record<string, unknown>> {
  const response = await fetch(path, {
    method: data ? "POST" : "GET", credentials: "same-origin", mode: "cors", cache: "no-store", redirect: "error", signal: AbortSignal.timeout(30_000),
    ...(data && { headers: { "content-type": "application/json" }, body: JSON.stringify(data) }),
  });
  const body = await response.json().catch(() => null) as Record<string, unknown> | null;
  if (!response.ok) throw new Error(typeof body?.error === "string" ? body.error : "That didn’t work. Try again.");
  return body ?? {};
}

const says = (failure: unknown) => failure instanceof Error && failure.name === "Error" ? failure.message : "Couldn’t reach Mint. Check your connection and try again.";

export function useStem() {
  const [stem, setStem] = useState<StemState | null>(null);
  const load = () => ask("/api/auth/stem").then((body) => setStem(readStem(body)), () => undefined);
  useEffect(() => { void load(); }, []);
  return { stem, load };
}

/** What a way through Stem ended with, if not well: `?stem=` in the address. */
const TROUBLE: Record<string, string> = {
  again: "That took too long, or began in another browser. Continue with Stem once more.",
  denied: "You said no at Stem, so nothing happened.",
  unreachable: "Stem doesn’t answer right now. Try again later.",
  failed: "Signing in with Stem didn’t work. Try again, or tell whoever runs this Mint.",
  off: "This Mint isn’t connected with Stem any more.",
  "sign-in": "Sign in to Mint first, then try again.",
  taken: "Another account here is connected with that person at Stem.",
  linked: "This account is connected with somebody else at Stem. Disconnect it first.",
  other: "That was somebody else at Stem. Confirm with the person this account is connected with.",
  waits: "Your request is still waiting. An administrator of this Mint has to let you in.",
  suspended: "Your account here is suspended. Ask whoever runs this Mint.",
};
export const stemTrouble = (word: string | null) => word === null ? null : Object.hasOwn(TROUBLE, word) ? TROUBLE[word]! : TROUBLE.failed!;

function Trouble({ children }: { children: ReactNode }) {
  return <p role="alert" className="rounded-lg bg-danger/10 px-4 py-3 text-sm text-danger">{children}</p>;
}

export const stemHref = (to: string, confirm = false) => `/api/auth/stem/sign-in?${new URLSearchParams({ ...(confirm && { confirm: "1" }), to })}`;
export const confirmHref = stemHref("/app/settings?section=account", true);

const quiet = "inline-flex min-h-11 items-center justify-center gap-2 rounded-full bg-elevated px-6 text-sm font-bold text-fg hover:bg-hover focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-mint";
const plain = "min-h-11 text-sm font-semibold text-muted underline-offset-4 hover:text-fg hover:underline";
const INVITE = "mint:stem-invite";
const invited = () => { try { return sessionStorage.getItem(INVITE) ?? ""; } catch { return ""; } };
const forgetInvite = () => { try { sessionStorage.removeItem(INVITE); } catch { /* It ends with the tab. */ } };

/** An invite is only in the part of the address that never leaves the browser, so it waits here meanwhile. */
function ContinueWithStem({ next, invite }: { next?: string; invite?: string }) {
  return <a href={stemHref(next ?? "/app")} onClick={() => { if (invite) try { sessionStorage.setItem(INVITE, invite); } catch { /* They can ask to join instead. */ } else forgetInvite(); }}
    className={clsx(quiet, "w-full")}><Waypoints className="size-5 text-mint" aria-hidden />Continue with Stem</a>;
}

function Or() {
  return <div aria-hidden className="my-6 flex items-center gap-4 text-xs text-muted before:h-px before:flex-1 before:bg-line after:h-px after:flex-1 after:bg-line">or</div>;
}

/** Above the form for a new account. */
export function JoinWithStem() {
  const { stem } = useStem();
  if (!stem) return null;
  return <><ContinueWithStem invite={readInvite(window.location.href)?.invite} /><Or /></>;
}

const heading = "text-4xl font-bold tracking-tight", under = "mt-3 text-muted";

export function SignIn({ children }: { children: ReactNode }) {
  const params = useSearchParams(), next = params.get("next") ?? undefined, trouble = stemTrouble(params.get("stem"));
  const { stem, load } = useStem();
  if (stem?.waiting && (!stem.waiting.asked || invited())) return <Arrived who={stem.waiting} next={next} onGone={load} />;
  return <>
    <h1 className={heading}>Welcome back.</h1>
    <p className={under}>Sign in to your listening room.</p>
    <div className="mt-10">
      {trouble && <div className="mb-6"><Trouble>{trouble}</Trouble></div>}
      <LoginForm next={next} />
      {stem && <><Or /><ContinueWithStem next={next} /></>}
    </div>
    {children}
  </>;
}

/** Whose account is it? Mint never decides that by an email, as anybody could have typed it at Stem. */
function Arrived({ who, next, onGone }: { who: NonNullable<StemState["waiting"]>; next?: string; onGone: () => Promise<void> }) {
  const [answer, setAnswer] = useState<"member" | "new" | null>(null);
  const [error, setError] = useState(""), [sent, setSent] = useState(false);
  const forget = async () => {
    setError("");
    try { await ask("/api/auth/stem/forget", {}); forgetInvite(); await onGone(); } catch (failure) { setError(says(failure)); }
  };
  if (sent) return <div role="status">
    <h1 className={clsx(heading, "flex items-center gap-3")}><CheckCircle2 className="size-8 shrink-0 text-mint" aria-hidden />Request sent</h1>
    <p className="mt-4 text-muted">An administrator of this Mint decides. Once they let you in, come back and continue with Stem.</p>
  </div>;
  return <>
    <h1 className={heading}>{answer === "member" ? "Your account here" : answer === "new" ? "New here" : `Hello, ${who.name}.`}</h1>
    <p className={under}>{answer === "member" ? "Sign in to it once more. From then on, Stem signs you in to it."
      : answer === "new" ? <>Your account is made with the name and email from Stem: {who.name}, <span className="break-words">{who.email}</span>.</>
      : "Stem knows you, but this Mint doesn’t yet. Do you have an account here already?"}</p>
    <div className="mt-10">
      {answer === null ? <div className="flex flex-col gap-3">
        <button type="button" autoFocus onClick={() => setAnswer("member")} className={quiet}>Yes, connect my account</button>
        <button type="button" onClick={() => setAnswer("new")} className={quiet}>No, I’m new</button>
        <button type="button" onClick={() => void forget()} className={plain}>I’m not {who.name}</button>
        {error && <Trouble>{error}</Trouble>}
      </div> : <>
        {answer === "member" ? <Connect email={who.email} next={next} /> : <Join open={who.open} next={next} onSent={() => setSent(true)} />}
        <button type="button" onClick={() => setAnswer(null)} className={clsx(plain, "mt-3 w-full")}>Back</button>
      </>}
    </div>
  </>;
}

type Said = { error?: string; email?: string };
const field = (form: FormData, name: string) => String(form.get(name) ?? "");

async function comeIn(next?: string) {
  const user = await browserSession();
  if (!user) throw new Error("Sign-in could not be confirmed. Check that cookies are enabled and try again.");
  enter(user, safeMemberDestination(next ?? null, window.location.origin));
}

function Connect({ email, next }: { email: string; next?: string }) {
  const [said, action] = useActionState<Said, FormData>(async (_, form) => {
    const email = field(form, "email").slice(0, 200);
    try { await ask("/api/auth/stem/link", { email, password: field(form, "password") }); forgetInvite(); await comeIn(next); return {}; }
    catch (failure) { return { error: says(failure), email }; }
  }, {});
  return <form action={action} className="flex flex-col gap-5">
    <Field label="Email" name="email" type="email" autoComplete="email" required defaultValue={said.email ?? email} />
    <Field label="Password for Mint" name="password" type="password" autoComplete="current-password" required autoFocus />
    {said.error && <Trouble>{said.error}</Trouble>}
    <SubmitButton pendingLabel="Connecting" className="w-full">Sign in and connect</SubmitButton>
  </form>;
}

function Join({ open, next, onSent }: { open: boolean; next?: string; onSent: () => void }) {
  const [invite, setInvite] = useState(invited), [agreed, setAgreed] = useState(false);
  const terms = toAgree(usePublicHome()?.legal ?? []), atOnce = open || !!invite;
  const [said, action] = useActionState<Said & { note?: string }, FormData>(async (_, form) => {
    const note = field(form, "note");
    try {
      const { joined } = await ask("/api/auth/stem/join", { ...(invite && { invite }), ...(note && { note }), ...(agreed && { agree: true }) });
      forgetInvite();
      if (joined === true) await comeIn(next); else onSent();
      return {};
    } catch (failure) { return { error: says(failure), note }; }
  }, {});
  return <form action={action} className="flex flex-col gap-5" noValidate>
    {!atOnce && <div>
      <label htmlFor="stem-note" className="mb-1.5 block text-sm font-semibold">Note for the admin <span className="font-normal text-muted">(optional)</span></label>
      <textarea id="stem-note" name="note" rows={3} maxLength={500} defaultValue={said.note} placeholder="How do you know us?"
        className="w-full rounded-lg bg-elevated px-4 py-3 text-fg outline-none ring-1 ring-line transition placeholder:text-faint hover:ring-faint focus:ring-2 focus:ring-mint" />
    </div>}
    {!!terms.length && <Terms pages={terms} checked={agreed} onChange={setAgreed} />}
    {said.error && <Trouble>{said.error}</Trouble>}
    <SubmitButton pendingLabel={atOnce ? "Joining" : "Sending request"} className="w-full">{atOnce ? "Join Mint" : "Ask to join"}</SubmitButton>
    {invite && said.error && <button type="button" onClick={() => { forgetInvite(); setInvite(""); }} className={plain}>Go on without the invite</button>}
  </form>;
}

/** The row in the settings of an account. */
export function StemRow({ me, row, onChanged }: { me: NonNullable<StemState["me"]>; row: string; onChanged: () => Promise<void> }) {
  const [open, setOpen] = useState(false), params = useSearchParams(), trouble = stemTrouble(params.get("stem"));
  const [said, action] = useActionState<Said, FormData>(async (_, form) => {
    try {
      if (me.linked) { await ask("/api/auth/stem/disconnect", {}); setOpen(false); navigate("/app/settings?section=account", true, { scroll: false }); await onChanged(); return {}; }
      const { to } = await ask("/api/auth/stem/connect", { current: field(form, "current") });
      if (typeof to !== "string" || !/^https?:\/\//.test(to)) throw new Error("That didn’t work. Try again.");
      window.location.assign(to);
      return {};
    } catch (failure) { return { error: says(failure) }; }
  }, {});
  const at = URL.canParse(me.address) ? new URL(me.address).host : me.address;
  return <>
    <button type="button" aria-expanded={open} onClick={() => setOpen(!open)} className={row}>
      <Link2 className="size-5 text-muted" aria-hidden />
      <span className="min-w-0 flex-1">{me.linked ? "Connected with Stem" : "Connect with Stem"}
        <span className="block break-words text-xs font-normal text-muted">{me.linked ? `You can sign in through ${at}.` : `One sign-in for all your apps, at ${at}.`}</span></span>
      <ChevronRight className={`size-5 text-muted transition-transform ${open ? "rotate-90" : ""}`} aria-hidden />
    </button>
    {trouble && !open && <div className="px-4 pb-4 sm:px-5"><Trouble>{trouble}</Trouble></div>}
    {open && <form action={action} noValidate className="flex max-w-md flex-col gap-4 px-4 pb-5 pt-1 sm:px-5">
      {me.linked ? me.password ? <p className="text-sm text-muted">After this you sign in with your email and password only.</p>
        : <p className="text-sm text-muted">Stem is your only way in. Choose a password first, then you can disconnect.</p>
        : <Field label="Current password" name="current" type="password" autoComplete="current-password" required />}
      {said.error && <Trouble>{said.error}</Trouble>}
      {(!me.linked || me.password) && <SubmitButton pendingLabel={me.linked ? "Disconnecting" : "Opening Stem"} className="self-start">{me.linked ? "Disconnect" : "Go to Stem"}</SubmitButton>}
    </form>}
  </>;
}

/** On the page of members, for administrators. */
export function StemJoinRule() {
  const { stem, load } = useStem();
  const [error, setError] = useState(""), [busy, setBusy] = useState(false);
  if (!stem || stem.join === null) return null;
  const change = async (join: boolean) => {
    setBusy(true); setError("");
    try { await ask("/api/admin/stem", { join }); await load(); } catch (failure) { setError(says(failure)); } finally { setBusy(false); }
  };
  return <div className="mt-6">
    <div className="flex items-center justify-between gap-4">
      <div className="min-w-0"><p className="text-sm font-semibold">People from Stem may join</p>
        <p className="text-sm text-muted">{stem.join ? "Whoever can sign in at your Stem gets an account here at once." : "Whoever comes from your Stem without an invite asks you first."}</p></div>
      <Switch label="People from Stem may join" checked={stem.join} disabled={busy} onCheckedChange={(on) => void change(on)} />
    </div>
    {error && <p role="alert" className="mt-2 text-sm text-danger">{error}</p>}
  </div>;
}
