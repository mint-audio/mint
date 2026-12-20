// What a member's plan is, how to change it, and what happens when something isn't in it.
import { useCallback, useEffect, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { ArrowRight, CircleAlert, Loader2, X } from "lucide-react";
import { free, membershipLine, offerFor, perksOf, planWith, qualityName, type Billing, type Every, type Missing, type Offer, type Plan } from "@mint/client/billing";
import { Dialog } from "@/components/ui/interactive";
import { useToast } from "@/components/ui/toast";
import { mintRequest } from "./assistant";
import Link from "./link";
import { navigate, useSearchParams } from "./navigation";
import { EveryToggle, OfferStrip, PlanCards } from "./plans";

let state: { billing: Billing | null; missing: Missing[] } = { billing: null, missing: [] };
const watchers = new Set<() => void>();
const put = (next: Partial<typeof state>) => { state = { ...state, ...next }; for (const watcher of watchers) watcher(); };
const watch = (watcher: () => void) => { watchers.add(watcher); return () => { watchers.delete(watcher); }; };
export const useBilling = () => useSyncExternalStore(watch, () => state, () => state);
const load = () => mintRequest<Billing>("/api/billing").then((billing) => put({ billing }), () => undefined);
const loadTerms = () => mintRequest<{ missing: Missing[] }>("/api/legal").then(({ missing }) => put({ missing }), () => undefined);
const says = (failure: unknown) => failure instanceof Error ? failure.message : "That didn’t work. Try again.";
const primary = "inline-flex min-h-12 items-center justify-center gap-2 rounded-full bg-mint px-6 font-extrabold text-mint-ink hover:bg-mint-strong disabled:opacity-60 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-mint";
const quiet = "inline-flex min-h-11 items-center justify-center rounded-full bg-elevated px-5 text-sm font-semibold hover:bg-hover focus-visible:outline-2 focus-visible:outline-mint";

/** Leads to Stripe's page. Terms that still have to be agreed to come first, and then it goes on by itself. */
function useCheckout() {
  const { showToast } = useToast();
  const [busy, setBusy] = useState("");
  const go = useCallback(async (key: string, path: string, body: object) => {
    setBusy(key);
    try { window.location.assign((await mintRequest<{ url: string }>(path, "POST", body)).url); }
    catch (failure) { setBusy(""); await loadTerms(); if (!state.missing.length) showToast(says(failure), "error"); }
  }, [showToast]);
  return { busy, pick: useCallback((plan: Plan, every: Every, offer?: Offer, code?: string) => go(plan.id, "/api/billing/checkout", { plan: plan.id, every, code: code || offer?.code }), [go]), portal: (cancel = false) => go(cancel ? "cancel" : "portal", "/api/billing/portal", { cancel }) };
}

/** Settings → Your plan. */
export function PlanPage() {
  const { billing } = useBilling(), { showToast } = useToast(), { busy, pick, portal } = useCheckout();
  const query = useSearchParams(), session = query.get("session"), wanted = query.get("pick"), back = session || query.get("changed");
  const [every, setEvery] = useState<Every>(query.get("every") === "month" ? "month" : "year"), [code, setCode] = useState(""), [checking, setChecking] = useState(!!back), started = useRef(false);
  useEffect(() => {
    if (!back) { void load(); return; }
    let active = true;
    void mintRequest<Billing>("/api/billing/refresh", "POST", session ? { session } : {}).then((next) => {
      if (!active) return;
      put({ billing: next });
      if (session && next.paying) showToast(`Welcome to ${next.membership?.name ?? "your plan"}`, "success");
    }, (failure: unknown) => { if (active) showToast(says(failure), "error"); }).finally(() => { if (active) { setChecking(false); navigate("/app/plan", true); } });
    return () => { active = false; };
  }, [back, session, showToast]);
  // Somebody chose a plan before they had an account: go on from there.
  const chosen = billing?.plans.find(({ id }) => id === wanted);
  useEffect(() => {
    if (!chosen || !billing || billing.paying || started.current) return;
    started.current = true;
    navigate("/app/plan", true);
    if (!free(chosen)) void pick(chosen, query.get("every") === "month" ? "month" : "year", offerFor(chosen, billing.offers));
  }, [billing, chosen, pick, query]);
  if (!billing || checking) return <div className="mx-auto max-w-5xl" role="status" aria-label="Loading your plan"><div className="h-40 animate-pulse rounded-3xl bg-white/10" /></div>;
  const { membership, paying } = billing, offer = billing.offers.find(({ endsAt }) => endsAt) ?? billing.offers[0];
  return <div className="mx-auto max-w-6xl space-y-10 pb-12">
    <header className="flex flex-wrap items-end justify-between gap-4"><div><p className="text-sm font-semibold text-muted">Your plan</p>
      <h1 className="text-4xl font-extrabold tracking-tight sm:text-5xl">{membership && membership.status !== "ended" ? membership.name : billing.everything ? "Everything" : billing.locked ? "No plan yet" : billing.plans.find(free)?.name ?? "Free"}</h1>
      {(billing.everything || membership) && <p className={`mt-2 ${membership?.status === "past_due" ? "font-semibold text-warn" : "text-muted"}`}>{membershipLine(billing)}</p>}</div>
      {paying && <div className="flex flex-wrap gap-2"><button type="button" className={quiet} disabled={!!busy} onClick={() => void portal()}>{membership?.status === "past_due" ? "Update your card" : "Card and invoices"}</button>
        {!membership?.cancelling && <button type="button" className={quiet} disabled={!!busy} onClick={() => void portal(true)}>Cancel</button>}
        {membership?.cancelling && <button type="button" className={primary} disabled={!!busy} onClick={() => void portal()}>Keep my plan</button>}</div>}</header>
    {billing.test && <p className="rounded-2xl bg-warn/15 px-5 py-3 text-sm text-warn">Payments are in test mode. Use card 4242 4242 4242 4242; nothing is charged.</p>}
    {billing.selling && !billing.everything && <section aria-label="Plans" className="space-y-6">
      {!paying && offer && <OfferStrip offer={offer} className="rounded-2xl bg-gradient-to-r from-[#e0408f] to-[#8b3df0] px-5 py-3 text-white" />}
      <EveryToggle every={every} onChange={setEvery} plans={billing.plans} />
      <PlanCards server={billing} plans={billing.plans} offers={billing.offers} currency={billing.currency} every={every} trial={billing.trial} current={billing.plan} currentEvery={paying ? membership?.every : null} busy={busy}
        pick={(plan, way, deal) => { if (free(plan)) { if (paying) void portal(true); } else void pick(plan, way, deal, code.trim()); }} />
      <label className="mx-auto flex max-w-xs items-center gap-2 text-sm text-muted"><span className="shrink-0">Have a code?</span><input value={code} maxLength={24} onChange={(event) => setCode(event.target.value.toUpperCase())} className="h-11 w-full rounded-full bg-black/25 px-4 font-semibold uppercase text-fg ring-1 ring-white/15 outline-none focus:ring-2 focus:ring-mint" /></label>
      <p className="text-center text-sm text-muted">Payments go through Stripe. Changing a plan shows the exact price before you confirm. <Link href="/legal/refunds" className="font-semibold text-fg hover:underline">Refunds and cancelling</Link></p></section>}
    <section className="rounded-3xl bg-black/20 p-6"><h2 className="text-xl font-bold">What you have</h2><ul className="mt-4 grid gap-3 sm:grid-cols-2">
      <li>{qualityName(billing.quality)}</li>{perksOf(billing).map(({ id, name }) => <li key={id} className={billing.perks[id] ? "" : "text-muted"}>{name}{billing.perks[id] ? "" : ". Not included"}</li>)}</ul></section>
  </div>;
}

/** Any part of Mint that a plan leaves out answers 402. One place hears that, whoever asked. */
function listen(heard: (perk: string) => void) {
  const plain = window.fetch;
  const heardFetch: typeof fetch = async (...args) => {
    const response = await plain(...args);
    if (response.status === 402) void response.clone().json().then((body: { upgrade?: string } | null) => { if (body?.upgrade) heard(body.upgrade); }, () => undefined);
    return response;
  };
  window.fetch = heardFetch;
  return () => { if (window.fetch === heardFetch) window.fetch = plain; };
}

/** Terms first, then a word about a plan when somebody reaches for something it would bring. */
export function BillingHost({ signOut }: { signOut(): void }) {
  const { billing, missing } = useBilling(), [perk, setPerk] = useState("");
  useEffect(() => { void load(); void loadTerms(); return listen((next) => { setPerk(next); void mintRequest("/api/billing/step", "POST", { step: "upgrade" }).catch(() => undefined); }); }, []);
  if (missing.length) return <TermsGate missing={missing} signOut={signOut} />;
  if (perk && billing) return <Upgrade key={perk} billing={billing} perk={perk} close={() => setPerk("")} />;
  return null;
}

function Upgrade({ billing, perk, close }: { billing: Billing; perk: string; close(): void }) {
  const { busy, pick } = useCheckout(), [every, setEvery] = useState<Every>("year");
  const plan = planWith(billing.plans, perk), about = perksOf(billing).find(({ id }) => id === perk);
  const title = about?.name ?? (perk === "listen" ? "Choose a plan to start listening" : "More from Mint");
  if (!plan || billing.paying) return <Dialog open onOpenChange={(open) => { if (!open) close(); }} title={title}><p className="mt-2 text-muted">{about ? `${about.pitch} It isn’t part of your plan.` : "This isn’t part of your plan."}</p>
    <button type="button" className={`${primary} mt-6 w-full`} onClick={() => { close(); navigate("/app/plan"); }}>See the plans<ArrowRight className="size-4" aria-hidden /></button></Dialog>;
  return <Dialog open onOpenChange={(open) => { if (!open) close(); }} title={title}>
    {about && <p className="mt-1 text-muted">{about.pitch}</p>}
    <div className="mt-6 space-y-5"><EveryToggle every={every} onChange={setEvery} plans={[plan]} />
      <PlanCards server={billing} plans={[{ ...plan, highlighted: true }]} offers={billing.offers} currency={billing.currency} every={every} trial={billing.trial} busy={busy} pick={(chosen, way, offer) => void pick(chosen, way, offer)} /></div>
    <button type="button" className="mt-4 min-h-11 w-full rounded-full text-sm font-semibold text-muted hover:text-fg" onClick={close}>Not now</button></Dialog>;
}

function TermsGate({ missing, signOut }: { missing: Missing[]; signOut(): void }) {
  const [agreed, setAgreed] = useState(false), [busy, setBusy] = useState(false), [error, setError] = useState(""), changed = missing.some((page) => page.changed);
  const accept = async () => {
    setBusy(true);
    try { put({ missing: (await mintRequest<{ missing: Missing[] }>("/api/legal/accept", "POST", { documents: missing, place: "web" })).missing }); }
    catch (failure) { setError(says(failure)); setBusy(false); }
  };
  return <div role="dialog" aria-modal aria-labelledby="terms-title" className="fixed inset-0 z-[90] grid place-items-center overflow-y-auto bg-bg/85 p-5 backdrop-blur-xl"><div className="w-full max-w-lg rounded-3xl bg-elevated p-7 shadow-floating">
    <h2 id="terms-title" className="text-2xl font-extrabold tracking-tight">{changed ? "Our terms have changed" : "Before you go on"}</h2>
    <p className="mt-2 text-muted">{changed ? "Read what is new, and agree to it to go on." : "Please read these and agree to them."}</p>
    <Terms pages={missing} checked={agreed} onChange={setAgreed} className="mt-5" />
    {error && <p role="alert" className="mt-3 text-sm text-danger">{error}</p>}
    <div className="mt-6 flex gap-2"><button type="button" className={`${primary} flex-1`} disabled={!agreed || busy} onClick={() => void accept()}>{busy && <Loader2 className="size-4 animate-spin" aria-hidden />}Agree and go on</button><button type="button" className={quiet} onClick={signOut}>Sign out</button></div></div></div>;
}

/** The box somebody ticks to agree, with the pages it is about. It is never ticked already. */
export function Terms({ pages, checked, onChange, name, className = "" }: { name?: string; pages: { kind: string; title: string }[]; checked: boolean; onChange(checked: boolean): void; className?: string }) {
  const links: ReactNode[] = pages.map(({ kind, title }, at) => <span key={kind}>{at ? at === pages.length - 1 ? " and the " : ", the " : ""}<a href={`/legal/${kind}`} target="_blank" rel="noreferrer" className="font-semibold text-fg underline underline-offset-4">{title.toLowerCase()}</a></span>);
  return <label className={`flex items-start gap-3 text-sm leading-relaxed text-muted ${className}`}><input type="checkbox" name={name} checked={checked} onChange={(event) => onChange(event.target.checked)} className="mt-0.5 size-5 shrink-0 accent-[var(--color-mint)]" /><span>I have read and agree to the {links}.</span></label>;
}

const SNOOZE = "mint:plan-card";
/** A quiet card on Home, for somebody who could have more. Closing it keeps it away for a month. */
export function PlanCard() {
  const { billing } = useBilling();
  const [hidden, setHidden] = useState(() => { try { return Number(localStorage.getItem(SNOOZE)) > Date.now(); } catch { return false; } });
  if (!billing) return null;
  const late = billing.membership?.status === "past_due";
  if (late || billing.locked) return <Link href="/app/plan" className="mb-6 flex min-h-16 items-center gap-4 rounded-3xl bg-warn/15 px-5 py-4 font-semibold text-warn"><CircleAlert className="size-6 shrink-0" aria-hidden /><span className="flex-1">{late ? "Your last payment didn’t go through. Update your card to keep your plan." : "Choose a plan to start listening."}</span><ArrowRight className="size-5" aria-hidden /></Link>;
  const plan = billing.plans.find(({ highlighted }) => highlighted) ?? planWith(billing.plans, "listen");
  if (hidden || !billing.selling || billing.everything || billing.paying || !plan) return null;
  const offer = offerFor(plan, billing.offers), close = () => { setHidden(true); try { localStorage.setItem(SNOOZE, String(Date.now() + 30 * 86_400_000)); } catch { /* Only until the page loads again, then. */ } };
  return <aside className="relative mb-6 overflow-hidden rounded-3xl bg-gradient-to-r from-[#0b8fb5] to-[#2fd797] p-5 pr-14 text-black sm:p-6"><p className="text-xl font-extrabold tracking-tight sm:text-2xl">{offer ? offer.title : billing.trial && plan.trialDays ? `${plan.name}, free for ${plan.trialDays} days` : `Get more with ${plan.name}`}</p>
    <p className="mt-1 max-w-lg text-sm font-medium text-black/75">{plan.blurb || "Better sound, mixes and music on your phone without a connection."}</p>
    <Link href="/app/plan" className="mt-4 inline-flex min-h-11 items-center gap-2 rounded-full bg-black px-5 text-sm font-bold text-white hover:bg-black/85">See the plans<ArrowRight className="size-4" aria-hidden /></Link>
    <button type="button" aria-label="Hide this for a month" onClick={close} className="absolute right-3 top-3 grid size-11 place-items-center rounded-full hover:bg-black/10"><X className="size-5" aria-hidden /></button></aside>;
}
