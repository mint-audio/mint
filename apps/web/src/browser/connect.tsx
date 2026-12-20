/** "Sign in with Mint": what an app wants, before it gets any of it. The sign-in itself is Mint's own page. */
import { useEffect, useState } from "react";
import { Check, ShieldCheck } from "lucide-react";
import * as z from "zod";
import { MintMark } from "@/components/logo";
import type { BrowserUser } from "./auth-api";
import { request } from "./agent-access";

const asking = z.object({
  app: z.object({ name: z.string(), homepage: z.string().nullable(), by: z.string().nullable() }),
  scopes: z.array(z.object({ id: z.string(), text: z.string() })), returnsTo: z.string().nullable(), known: z.boolean(),
});
const leaving = z.object({ redirect: z.string() });
type Asking = z.infer<typeof asking>;

/** Only to where the server says; it checked the address against what the app registered. */
const leave = (value: unknown) => {
  const { redirect } = leaving.parse(value);
  if (/^(javascript|data|blob|file):/i.test(redirect.trim())) throw new Error("This app wants to send you to an address Mint doesn’t trust.");
  window.location.assign(redirect);
};

export function ConnectPage({ user, query, onSwitch }: { user: BrowserUser; query: string; onSwitch(): Promise<void> }) {
  const [shown, setShown] = useState<Asking | null>(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const failed = (failure: unknown) => { setBusy(false); setError(failure instanceof Error && failure.name === "Error" ? failure.message : "Couldn’t reach Mint. Try again."); };
  useEffect(() => {
    let current = true;
    void request(`/api/oauth/request?${query}`, "GET").then((body) => {
      if (!current) return;
      if (leaving.safeParse(body).success) leave(body); else setShown(asking.parse(body));
    }).catch((failure) => { if (current) failed(failure); });
    return () => { current = false; };
  }, [query]);
  const answer = async (allow: boolean) => {
    setBusy(true); setError("");
    try { leave(await request("/api/oauth/answer", "POST", { query, allow })); } catch (failure) { failed(failure); }
  };
  const button = "inline-flex min-h-12 w-full items-center justify-center rounded-full px-6 font-bold focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-mint disabled:opacity-50";
  return <div className="mx-auto w-full max-w-md px-5 py-12 sm:py-20">
    <div className="theme-edge rounded-3xl bg-elevated p-6 shadow-floating sm:p-8">
      <MintMark className="size-12" />
      {!shown ? error ? <><h1 className="mt-6 text-2xl font-bold">Couldn’t connect</h1><p role="alert" className="mt-2 text-muted">{error}</p></>
        : <p role="status" className="mt-6 text-muted">Checking the app…</p> : <>
        <h1 className="mt-6 text-2xl font-bold tracking-tight break-words">{shown.known ? `Continue to ${shown.app.name}?` : `${shown.app.name} wants to use your Mint account`}</h1>
        <p className="mt-2 text-sm text-muted">Signed in as <span className="font-semibold text-fg">{user.name}</span> ({user.email}). <button type="button" className="min-h-11 underline" onClick={() => void onSwitch()}>Not you?</button></p>
        <p className="mt-4 text-sm font-semibold">It will be able to:</p>
        <ul className="mt-2 space-y-2">{shown.scopes.map(({ id, text }) => <li key={id} className="flex gap-3 text-sm"><Check aria-hidden className="mt-0.5 size-4 shrink-0 text-mint" />{text}</li>)}</ul>
        <p className="mt-5 flex gap-3 text-xs text-muted"><ShieldCheck aria-hidden className="size-4 shrink-0" /><span>It never sees your password and gets no admin rights. {shown.app.by
          ? <>Added by {shown.app.by}, a member here.</> : <>This app added itself and nobody here has checked it. Only continue if you started this.</>}
          {shown.returnsTo && <> You go back to <span className="font-semibold text-fg break-all">{shown.returnsTo}</span>.</>} You can disconnect it any time in Settings.</span></p>
        {error && <p role="alert" className="mt-4 text-sm text-danger">{error}</p>}
        <div className="mt-6 space-y-2">
          <button type="button" disabled={busy} onClick={() => void answer(true)} className={`${button} bg-mint text-mint-ink`}>{busy ? "One moment…" : "Allow"}</button>
          <button type="button" disabled={busy} onClick={() => void answer(false)} className={`${button} hover:bg-hover`}>Don’t allow</button>
        </div>
      </>}
    </div>
  </div>;
}
