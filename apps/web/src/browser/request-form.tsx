import { CheckCircle2 } from "lucide-react";
import { useActionState, useEffect, useRef, useState } from "react";
import { awaitApproval } from "@mint/client/joining";
import { Field, SubmitButton } from "@/components/form";
import { Button } from "@/components/ui/primitives";
import { enter, requestAccess, type FormState } from "./auth-actions";
import { browserLogin } from "./auth-api";
import { toAgree, type LegalPage } from "@mint/client/billing";
import { Terms } from "./billing";
import Link from "./link";

/** Stays on screen after asking to join, and opens Mint by itself once an admin says yes. */
function Waiting({ email, password }: { email: string; password: string }) {
  const [message, setMessage] = useState("");
  const [over, setOver] = useState(false);
  const [checking, setChecking] = useState(false);
  const watch = useRef<ReturnType<typeof awaitApproval> | null>(null);
  useEffect(() => {
    const current = watch.current = awaitApproval(() => browserLogin(email, password), (user) => enter(user, "/app"),
      (text, final) => { setMessage(text); setOver(final); });
    return current.stop;
  }, [email, password]);
  const check = async () => { setChecking(true); setMessage(""); await watch.current?.check(); setChecking(false); };
  return <div className="rounded-2xl border border-line/70 bg-elevated p-6 sm:p-8">
    <h2 className="flex items-center gap-3 text-2xl font-bold" role="status"><CheckCircle2 className="size-7 shrink-0 text-mint" aria-hidden />Request sent</h2>
    {!over && <p className="mt-3 text-sm leading-relaxed text-muted">Keep this page open and Mint starts by itself once an admin lets you in. If you close it, sign in later with the email and password you just chose.</p>}
    {message && <p role="alert" className="mt-4 text-sm text-warn">{message}</p>}
    <div className="mt-6 flex flex-wrap gap-3">
      {over ? <Link href="/login" className="inline-flex min-h-11 items-center rounded-full bg-mint px-5 text-sm font-bold text-mint-ink hover:bg-mint-strong">Go to Sign in</Link>
        : <Button type="button" loading={checking} onClick={() => void check()}>{checking ? "Checking" : "Check now"}</Button>}
    </div>
  </div>;
}

export function RequestForm({ invite, onDropInvite, legal, selling, pick, every }: { invite?: string; onDropInvite: () => void; legal: LegalPage[]; /** Accounts open at once, without asking anybody. */ selling: boolean; pick?: string; every: string }) {
  const [agreed, setAgreed] = useState(false), terms = toAgree(legal);
  const [state, action] = useActionState<FormState, FormData>(requestAccess, {});
  if (state.joined) return <div className="rounded-2xl border border-line/70 bg-elevated p-6 sm:p-8" role="status">
    <h2 className="flex items-center gap-3 text-2xl font-bold"><CheckCircle2 className="size-7 shrink-0 text-mint" aria-hidden />You&rsquo;re in</h2>
    <p className="mt-2 text-sm text-muted">Your account is ready. Sign in to start listening.</p>
    <Link href="/login" className="mt-6 inline-flex min-h-11 items-center rounded-full bg-mint px-5 text-sm font-bold text-mint-ink hover:bg-mint-strong">Sign in</Link>
  </div>;
  if (state.waiting) return <Waiting {...state.waiting} />;
  const fe = state.fieldErrors ?? {};
  const v = state.values ?? {};
  return (
    <form action={action} className="flex flex-col gap-5" noValidate>
      <Field label="Name" name="name" autoComplete="name" required error={fe.name} defaultValue={v.name} />
      <Field label="Email" name="email" type="email" autoComplete="email" required error={fe.email} defaultValue={v.email} />
      <Field label="Password" name="password" type="password" autoComplete="new-password" required minLength={10} error={fe.password} hint="At least 10 characters." />
      <Field label="Confirm password" name="confirm" type="password" autoComplete="new-password" required error={fe.confirm} />
      {invite ? <input type="hidden" name="invite" value={invite} /> : selling ? pick && <><input type="hidden" name="pick" value={pick} /><input type="hidden" name="every" value={every} /></> : <div>
        <label htmlFor="f-note" className="mb-1.5 block text-sm font-semibold">
          Note for the admin <span className="font-normal text-faint">(optional)</span>
        </label>
        <textarea
          id="f-note"
          name="note"
          rows={3}
          maxLength={500}
          defaultValue={v.note}
          placeholder="How do you know us?"
          className="w-full rounded-lg bg-elevated px-4 py-3 text-fg placeholder:text-faint outline-none ring-1 ring-line transition hover:ring-faint focus:ring-2 focus:ring-mint"
        />
      </div>}
      {/* Honeypot: hidden from people, tempting to bots. */}
      <div aria-hidden className="absolute -left-[9999px]">
        <label>
          Website <input name="website" tabIndex={-1} autoComplete="off" />
        </label>
      </div>
      {!!terms.length && <div><Terms pages={terms} checked={agreed} onChange={setAgreed} name="agree" />{fe.agree && !agreed && <p role="alert" className="mt-2 text-sm text-danger">{fe.agree}</p>}</div>}
      {state.error && <p className="rounded-lg bg-danger/10 px-4 py-3 text-sm text-danger" role="alert">{state.error}</p>}
      <SubmitButton pendingLabel={invite || selling ? "Joining" : "Sending request"} className="w-full">{invite ? "Join Mint" : selling ? pick ? "Go on" : "Make my account" : "Send request"}</SubmitButton>
      {invite && state.error && <button type="button" onClick={onDropInvite}
        className="min-h-11 text-sm font-semibold text-muted underline-offset-4 hover:text-fg hover:underline">Ask to join without an invite</button>}
    </form>
  );
}
