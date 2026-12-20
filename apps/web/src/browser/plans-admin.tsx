// Admin portal → More → Plans: what is sold, to whom, under which terms. Without billing only the legal pages are here.
import { useCallback, useEffect, useState, type FormEvent, type ReactNode } from "react";
import { Check, Circle, CreditCard, ExternalLink, Gift, Loader2, Pencil, Plus } from "lucide-react";
import { money, perksOf, qualityName, type Offer, type PerkInfo, type Plan, type Quality } from "@mint/client/billing";
import { Dialog, Switch } from "@/components/ui/interactive";
import { useToast } from "@/components/ui/toast";
import { mintRequest } from "./assistant";
import type { BrowserUser } from "./auth-api";
import { useBilling } from "./billing";
import Link from "./link";
import { RichText } from "./rich-text";
import { AdminHeader, Badge, Field, field, panel, primary, secondary } from "./stations-admin/shared";

type AdminPlan = Plan & { state: "draft" | "open" | "closed"; members: number };
type AdminOffer = Offer & { id: string; live: boolean; uses: number; maxUses: number | null };
type Member = { id: string; name: string; email: string; plan: string | null; planName: string | null; status: string; gift: boolean; endsAt: string | null; cancelling: boolean; every: string | null };
type Settings = { business?: string; address?: string; country?: string; email?: string; currency?: string; headline?: string; text?: string; tax?: boolean; age?: number; refundDays?: number };
type Shop = { /** What plugins bring to a plan. */ extra?: PerkInfo[]; selling: boolean; test: boolean; settings: Settings; ready: { id: string; done: boolean; text: string; help: string }[]; plans: AdminPlan[]; offers: AdminOffer[]; members: Member[];
  numbers: Record<"monthly" | "paying" | "trialing" | "late" | "leaving" | "gifts", number>; steps: Partial<Record<"home" | "plans" | "signup" | "checkout" | "trial" | "paid" | "upgrade" | "ended", number>> };
type Page = { kind: string; title: string; draft: string; agrees: boolean; version: number | null; body: string | null; publishedAt: string | null; agreed: number | null };
type Reload = () => Promise<void>;
const at = "/api/admin/billing";
const says = (failure: unknown) => failure instanceof Error ? failure.message : "That didn’t work. Try again.";
const Row = ({ children }: { children: ReactNode }) => <div className="[&>*]:flex [&>*]:w-full [&>*]:justify-between">{children}</div>;
const tabs = [["overview", "Overview"], ["plans", "Plans"], ["offers", "Offers"], ["members", "Members"], ["legal", "Legal"], ["business", "Business"]] as const;
type Tab = typeof tabs[number][0];
const day = (value: string) => new Date(value).toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" });

export function BrowserPlansAdmin({ user }: { user: BrowserUser }) {
  const available = useBilling().billing?.available;
  const [tab, setTab] = useState<Tab>("overview"), [shop, setShop] = useState<Shop | null>(null), [error, setError] = useState("");
  const load = useCallback(() => mintRequest<Shop>(at).then((next) => { setShop(next); setError(""); }, (failure: unknown) => setError(says(failure))), []);
  useEffect(() => { if (available && user.role === "admin") void load(); }, [available, load, user.role]);
  if (user.role !== "admin") return <p role="status" className="text-muted">An administrator account is required for this page.</p>;
  if (!available) return <section className="mx-auto max-w-5xl space-y-6 pb-10">
    <AdminHeader icon={CreditCard} title="Plans" description="Selling memberships is off, so everybody you let in listens for free. Your legal pages are below: what people read before they join, and have to agree to.">
      <Badge>Selling is off</Badge>
    </AdminHeader>
    <div className={`${panel} text-sm text-muted`}><p className="font-semibold text-fg">Want to sell memberships?</p>
      <p className="mt-1">In the launcher’s Settings turn on <strong className="text-fg">Sell memberships</strong>, or set <code className="rounded bg-bg/60 px-1.5 py-0.5 font-mono text-xs text-fg [overflow-wrap:anywhere]">enabled = true</code> under <code className="rounded bg-bg/60 px-1.5 py-0.5 font-mono text-xs text-fg">[billing]</code>. Plans, offers and members show up here.</p></div>
    <h2 className="text-xl font-bold">Legal pages</h2><Legal /></section>;
  return <section className="mx-auto max-w-6xl space-y-6 pb-10">
    <AdminHeader icon={CreditCard} title="Plans" description={<>{shop?.selling ? "Sign-up is open." : "Nothing is sold yet."}{shop?.test ? " Stripe is in test mode, so no real money moves." : ""}</>}
      actions={<Link href="/plans" className={secondary}>See what visitors see<ExternalLink className="size-4" aria-hidden /></Link>} />
    <div role="tablist" aria-label="Plans" className="flex gap-1 overflow-x-auto">{tabs.map(([id, label]) => <button key={id} type="button" role="tab" aria-selected={tab === id} onClick={() => setTab(id)} className={`min-h-11 shrink-0 rounded-full px-4 text-sm font-bold ${tab === id ? "bg-fg text-bg" : "text-muted hover:text-fg"}`}>{label}</button>)}</div>
    {error && <div role="alert" className={panel}><p>{error}</p><button type="button" className={`${secondary} mt-3`} onClick={() => void load()}>Try again</button></div>}
    {tab === "legal" ? <Legal changed={load} /> : !shop ? !error && <div aria-label="Loading" className="h-72 animate-pulse rounded-2xl bg-elevated" />
      : tab === "overview" ? <Overview shop={shop} reload={load} go={setTab} /> : tab === "plans" ? <Plans shop={shop} reload={load} /> : tab === "offers" ? <Offers shop={shop} reload={load} /> : tab === "members" ? <Members shop={shop} reload={load} /> : <Business key={JSON.stringify(shop.settings)} settings={shop.settings} reload={load} />}
  </section>;
}

/** Runs one change, says what went wrong, and shows how things are now. */
function useRun(reload: Reload) {
  const { showToast } = useToast(), [busy, setBusy] = useState("");
  return { busy, run: async (key: string, work: () => Promise<unknown>, done?: string) => { setBusy(key); try { await work(); if (done) showToast(done, "success"); await reload(); return true; } catch (failure) { showToast(says(failure), "error"); return false; } finally { setBusy(""); } } };
}

function Overview({ shop, reload, go }: { shop: Shop; reload: Reload; go(tab: Tab): void }) {
  const { busy, run } = useRun(reload), { numbers, steps } = shop, ready = shop.ready.every(({ done }) => done), currency = shop.settings.currency ?? "usd";
  const where: Record<string, Tab> = { business: "business", legal: "legal", plans: "plans" };
  const way = [["home", "Saw the front page"], ["plans", "Looked at the plans"], ["signup", "Made an account"], ["checkout", "Went to pay"], ["trial", "Started a trial"], ["paid", "Paid"]] as const, most = Math.max(1, ...way.map(([step]) => steps[step] ?? 0));
  return <>
    {(!shop.selling || !ready) && <section className={panel} aria-labelledby="ready"><h2 id="ready" className="text-lg font-bold">Before you open</h2><ul className="mt-4 space-y-4">{shop.ready.map((step) => <li key={step.id} className="flex gap-3">{step.done ? <span className="grid size-6 shrink-0 place-items-center rounded-full bg-mint text-mint-ink"><Check className="size-4" strokeWidth={3} aria-label="Done" /></span> : <Circle className="size-6 shrink-0 text-muted" aria-label="Not done" />}
      <div className="min-w-0 flex-1"><p className="font-semibold">{step.text}</p><p className="text-sm text-muted">{step.help}</p></div>{!step.done && where[step.id] && <button type="button" className={`${secondary} self-center`} onClick={() => go(where[step.id]!)}>Do it</button>}</li>)}</ul></section>}
    <div className="flex flex-wrap items-center gap-4 rounded-2xl bg-elevated p-5"><div className="min-w-0 flex-1"><p className="font-bold">{shop.selling ? "People can sign up and pay" : "Sign-up is closed"}</p><p className="text-sm text-muted">{shop.selling ? "Closing it stops new sales. Whoever pays keeps their plan." : "Everybody who is here when you open keeps everything for free."}</p></div>
      <button type="button" className={shop.selling ? secondary : primary} disabled={!!busy || (!shop.selling && !ready)} onClick={() => void run("open", () => mintRequest(`${at}/open`, "PUT", { open: !shop.selling }), shop.selling ? "Closed" : "Open for sign-ups")}>{busy === "open" && <Loader2 className="size-4 animate-spin" aria-hidden />}{shop.selling ? "Close" : "Open"}</button></div>
    <dl className="grid gap-3 sm:grid-cols-2 lg:grid-cols-4">{([["Every month", money(numbers.monthly, currency), "Before offers, tax and Stripe’s fee"], ["Paying", numbers.paying, `${numbers.late} with a late payment`], ["Trying it", numbers.trialing, "In their free trial"], ["Leaving", numbers.leaving, "Cancelled, and still here"]] as const).map(([label, value, note]) => <div key={label} className="rounded-2xl bg-elevated p-5"><dt className="text-sm font-semibold text-muted">{label}</dt><dd className="mt-1 text-4xl font-extrabold tracking-tight tabular-nums">{value}</dd><dd className="mt-1 text-xs text-muted">{note}</dd></div>)}</dl>
    <section className={panel} aria-labelledby="way"><h2 id="way" className="text-lg font-bold">From visitor to member, the last 30 days</h2><p className="mt-0.5 text-sm text-muted">Counted without who. {steps.upgrade ?? 0} times a member reached for something outside their plan, and {steps.ended ?? 0} memberships ended.</p>
      <ol className="mt-5 space-y-3">{way.map(([step, label]) => <li key={step} className="grid grid-cols-[9.5rem_1fr_3.5rem] items-center gap-3 text-sm"><span className="font-semibold">{label}</span><span className="h-3 rounded-full bg-bg/60"><i className="block h-full rounded-full bg-mint" style={{ width: `${100 * (steps[step] ?? 0) / most}%` }} /></span><span className="text-right font-semibold tabular-nums">{(steps[step] ?? 0).toLocaleString()}</span></li>)}</ol></section>
  </>;
}

const blank: AdminPlan = { id: "", name: "", blurb: "", badge: "", points: [], quality: "best", perks: { downloads: true, mix: true, videos: true, assistant: true }, month: 999, year: 9900, trialDays: 14, highlighted: false, state: "draft", members: 0 };
/** Three plans that work together: a free one to get to know Mint, one in the middle, and the one most people should take. */
const examples: AdminPlan[] = [
  { ...blank, name: "Free", blurb: "Get to know Mint", quality: "small", perks: {}, month: 0, year: null, trialDays: 0 },
  { ...blank, name: "Plus", blurb: "Better sound, and music on the go", quality: "standard", perks: { downloads: true, sing: true }, month: 499, year: 4900 },
  { ...blank, name: "Max", blurb: "Everything Mint can do, as good as it sounds", badge: "Most popular", highlighted: true },
];
/** A new plan starts with all of it, and an example only with what this server has. */
const starting = (plan: AdminPlan, shop: Shop): AdminPlan => ({ ...plan, perks: Object.fromEntries(perksOf(shop).map(({ id }) => [id, plan.perks === blank.perks || plan.perks[id] === true])) });
const states = { draft: "Draft", open: "Open", closed: "Closed" } as const;

function Plans({ shop, reload }: { shop: Shop; reload: Reload }) {
  const [draft, setDraft] = useState<{ plan: AdminPlan; position: number } | null>(null), { busy, run } = useRun(reload), currency = shop.settings.currency ?? "usd";
  return <><div className="flex flex-wrap justify-end gap-2">{!shop.plans.length && <button type="button" className={secondary} disabled={!!busy} onClick={() => void run("examples", async () => { for (const [position, plan] of examples.entries()) await mintRequest(`${at}/plans`, "POST", { ...starting(plan, shop), position }); }, "Three drafts to start from")}>Start with examples</button>}
    <button type="button" className={primary} onClick={() => setDraft({ plan: starting(blank, shop), position: shop.plans.length })}><Plus className="size-4" aria-hidden />New plan</button></div>
    {!shop.plans.length && <p className={`${panel} text-muted`}>No plans yet. A free plan lets people get to know Mint; without one, nothing plays until they pay.</p>}
    <ul className="grid gap-4 md:grid-cols-2 lg:grid-cols-3">{shop.plans.map((plan, position) => <li key={plan.id} className={`${panel} flex flex-col`}><div className="flex items-center justify-between gap-2"><h2 className="text-xl font-extrabold">{plan.name}</h2><span className={`rounded-full px-2.5 py-1 text-xs font-bold ${plan.state === "open" ? "bg-mint text-mint-ink" : "bg-hover text-muted"}`}>{states[plan.state]}</span></div>
      <p className="mt-1 text-sm text-muted">{plan.blurb}</p><p className="mt-3 font-semibold">{plan.month === 0 ? "Free" : [plan.month ? `${money(plan.month, currency)} a month` : "", plan.year ? `${money(plan.year, currency)} a year` : ""].filter(Boolean).join(", ")}</p>
      <p className="mt-1 text-sm text-muted">{qualityName(plan.quality)}{plan.trialDays ? `. ${plan.trialDays} days free` : ""}</p><p className="mt-3 text-sm">{perksOf(shop).filter(({ id }) => plan.perks[id]).map(({ name }) => name).join(". ") || "Listening only"}</p>
      <div className="mt-auto flex items-center justify-between gap-2 pt-5"><span className="text-sm text-muted">{plan.members} {plan.members === 1 ? "member" : "members"}</span><button type="button" className={secondary} onClick={() => setDraft({ plan, position })}><Pencil className="size-4" aria-hidden />Edit</button></div></li>)}</ul>
    {draft && <PlanEditor {...draft} perks={perksOf(shop)} currency={currency} close={() => setDraft(null)} reload={reload} />}</>;
}

const cents = (text: string) => { const value = Number(text.replace(",", ".")); return text.trim() && Number.isFinite(value) ? Math.round(value * 100) : null; };
const typed = (value: number | null) => value === null ? "" : (value / 100).toFixed(value % 100 ? 2 : 0);

function PlanEditor({ plan, perks, position, currency, close, reload }: { plan: AdminPlan; perks: PerkInfo[]; position: number; currency: string; close(): void; reload: Reload }) {
  const [now, setNow] = useState(plan), [month, setMonth] = useState(typed(plan.month)), [year, setYear] = useState(typed(plan.year)), [points, setPoints] = useState(plan.points.join("\n")), { busy, run } = useRun(reload);
  const set = (part: Partial<AdminPlan>) => setNow((before) => ({ ...before, ...part }));
  const monthly = cents(month), yearly = cents(year);
  const save = (event: FormEvent) => { event.preventDefault(); void run("save", () => mintRequest(`${at}/plans${plan.id && `/${plan.id}`}`, plan.id ? "PUT" : "POST", { ...now, position, month: monthly, year: yearly || null, points: points.split("\n") }), "Plan saved").then((saved) => { if (saved) close(); }); };
  return <Dialog open onOpenChange={(open) => { if (!open) close(); }} title={plan.id ? `Edit ${plan.name}` : "New plan"}><form className="mt-2 space-y-5" onSubmit={save}>
    <div className="grid gap-4 sm:grid-cols-2"><Field label="Name"><input className={field} required maxLength={40} value={now.name} onChange={(event) => set({ name: event.target.value })} /></Field><Field label="Badge" hint="Optional"><input className={field} maxLength={30} placeholder="Most popular" value={now.badge} onChange={(event) => set({ badge: event.target.value })} /></Field></div>
    <Field label="In one line"><input className={field} maxLength={200} value={now.blurb} onChange={(event) => set({ blurb: event.target.value })} /></Field>
    <div className="grid gap-4 sm:grid-cols-3"><Field label={`A month, ${currency.toUpperCase()}`} hint="0 = free"><input className={field} inputMode="decimal" value={month} onChange={(event) => setMonth(event.target.value)} /></Field><Field label={`A year, ${currency.toUpperCase()}`} hint="Optional"><input className={field} inputMode="decimal" value={year} onChange={(event) => setYear(event.target.value)} /></Field><Field label="Free trial, days"><input className={field} type="number" min={0} max={90} value={now.trialDays} onChange={(event) => set({ trialDays: Number(event.target.value) })} /></Field></div>
    {!!monthly && !!yearly && <p className="text-sm text-muted">{yearly < monthly * 12 ? `Paying yearly saves ${Math.floor(100 * (1 - yearly / (monthly * 12)))}%. The price of ten months is what people expect.` : "A year costs as much as twelve months or more, so nobody will choose it."}</p>}
    {!!plan.members && (monthly !== plan.month || (yearly || null) !== plan.year) && <p className="rounded-xl bg-warn/15 p-3 text-sm text-warn">The new price is for new members. The {plan.members} on this plan keep paying what they pay now.</p>}
    <Field label="Sound"><select className={`${field} flex items-center justify-between`} value={now.quality} onChange={(event) => set({ quality: event.target.value as Quality })}>{(["small", "standard", "best"] as const).map((quality) => <option key={quality} value={quality}>{qualityName(quality)}</option>)}</select></Field>
    <fieldset className="space-y-3"><legend className="mb-2 text-xs font-bold text-muted">Included</legend>{perks.map(({ id, name }) => <Row key={id}><Switch showLabel label={name} checked={!!now.perks[id]} onCheckedChange={(checked) => set({ perks: { ...now.perks, [id]: checked } })} /></Row>)}</fieldset>
    <Field label="More lines for its card" hint="One per line"><textarea className={field} rows={3} value={points} onChange={(event) => setPoints(event.target.value)} /></Field>
    <Switch showLabel label="Make it stand out" checked={now.highlighted} onCheckedChange={(highlighted) => set({ highlighted })} />
    <Field label="State"><select className={`${field} flex items-center justify-between`} value={now.state} onChange={(event) => set({ state: event.target.value as AdminPlan["state"] })}><option value="draft">Draft. Only you see it</option><option value="open">Open. People can choose it</option><option value="closed">Closed. Who has it keeps it</option></select></Field>
    <div className="flex gap-2"><button className={`${primary} flex-1`} disabled={!!busy}>{busy === "save" && <Loader2 className="size-4 animate-spin" aria-hidden />}Save</button>{plan.id && !plan.members && <button type="button" className={`${secondary} text-danger`} disabled={!!busy} onClick={() => void run("delete", () => mintRequest(`${at}/plans/${plan.id}`, "DELETE"), "Plan deleted").then((gone) => { if (gone) close(); })}>Delete</button>}</div>
  </form></Dialog>;
}

const audiences: Record<Offer["audience"], [string, string]> = {
  all: ["Everybody", "Shown on the front page, the plans and the card on Home"], back: ["People who left", "Shown to them when they look at the plans again"], stay: ["People who cancel", "Stripe offers it once on the page where they cancel. Saying no works with one press"], code: ["Whoever has the code", "Never shown. Give it to a partner, a school or a friend"],
};

function Offers({ shop, reload }: { shop: Shop; reload: Reload }) {
  const [writing, setWriting] = useState(false), { busy, run } = useRun(reload);
  return <><div className="flex justify-end"><button type="button" className={primary} onClick={() => setWriting(true)}><Plus className="size-4" aria-hidden />New offer</button></div>
    {!shop.offers.length && <p className={`${panel} text-muted`}>No offers yet. A discount with a real last day works best. Mint shows the time that is truly left, and the normal price next to it.</p>}
    <ul className="space-y-3">{shop.offers.map((offer) => { const over = !offer.live || (!!offer.endsAt && Date.parse(offer.endsAt) < Date.now()) || (offer.maxUses !== null && offer.uses >= offer.maxUses); return <li key={offer.id} className={`${panel} flex flex-wrap items-center gap-4 ${over ? "opacity-60" : ""}`}><span className="grid h-14 w-20 shrink-0 place-items-center rounded-xl bg-action text-xl font-extrabold text-action-ink">−{offer.percent}%</span>
      <div className="min-w-0 flex-1"><p className="font-bold">{offer.title} <code className="ml-1 rounded bg-hover px-2 py-0.5 text-xs">{offer.code}</code></p><p className="text-sm text-muted">{audiences[offer.audience][0]}. {offer.months ? `For ${offer.months} ${offer.months === 1 ? "month" : "months"}` : "First payment"}. {offer.endsAt ? `Until ${day(offer.endsAt)}` : "No last day"}. Used {offer.uses}{offer.maxUses ? ` of ${offer.maxUses}` : ""} times.</p></div>
      {over && offer.live ? <span className="text-sm text-muted">Over</span> : <button type="button" className={secondary} disabled={busy === offer.id} onClick={() => void run(offer.id, () => mintRequest(`${at}/offers/${offer.id}`, "PUT", { live: !offer.live }))}>{offer.live ? "Stop" : "Start again"}</button>}</li>; })}</ul>
    {writing && <OfferEditor plans={shop.plans.filter((plan) => plan.month !== 0)} close={() => setWriting(false)} reload={reload} />}</>;
}

function OfferEditor({ plans, close, reload }: { plans: AdminPlan[]; close(): void; reload: Reload }) {
  const [now, setNow] = useState({ title: "", code: "", percent: 50, months: 3, audience: "all" as Offer["audience"], ends: "", maxUses: "", plans: [] as string[] }), { busy, run } = useRun(reload);
  const set = (part: Partial<typeof now>) => setNow((before) => ({ ...before, ...part }));
  const save = (event: FormEvent) => { event.preventDefault(); void run("save", () => mintRequest(`${at}/offers`, "POST", { ...now, months: now.months || null, endsAt: now.ends ? new Date(`${now.ends}T23:59:59`).toISOString() : null, maxUses: now.maxUses ? Number(now.maxUses) : null }), "Offer started").then((saved) => { if (saved) close(); }); };
  return <Dialog open onOpenChange={(open) => { if (!open) close(); }} title="New offer"><form className="mt-2 space-y-5" onSubmit={save}>
    <Field label="Title" hint="People see it"><input className={field} required maxLength={80} placeholder="Winter: half price for three months" value={now.title} onChange={(event) => set({ title: event.target.value })} /></Field>
    <div className="grid gap-4 sm:grid-cols-3"><Field label="Percent off"><input className={field} type="number" required min={1} max={100} value={now.percent} onChange={(event) => set({ percent: Number(event.target.value) })} /></Field><Field label="For months" hint="0 = first payment"><input className={field} type="number" min={0} max={36} value={now.months} onChange={(event) => set({ months: Number(event.target.value) })} /></Field><Field label="Code"><input className={`${field} uppercase`} required pattern="[A-Za-z0-9]{3,24}" value={now.code} onChange={(event) => set({ code: event.target.value })} /></Field></div>
    <Field label="For"><select className={`${field} flex items-center justify-between`} value={now.audience} onChange={(event) => set({ audience: event.target.value as Offer["audience"] })}>{(Object.keys(audiences) as Offer["audience"][]).map((id) => <option key={id} value={id}>{audiences[id][0]}</option>)}</select></Field><p className="-mt-3 text-sm text-muted">{audiences[now.audience][1]}</p>
    <div className="grid gap-4 sm:grid-cols-2"><Field label="Last day" hint="Optional"><input className={field} type="date" value={now.ends} onChange={(event) => set({ ends: event.target.value })} /></Field><Field label="At most this many people" hint="Optional"><input className={field} type="number" min={1} value={now.maxUses} onChange={(event) => set({ maxUses: event.target.value })} /></Field></div>
    {plans.length > 1 && <fieldset className="space-y-3"><legend className="mb-2 text-xs font-bold text-muted">Only for these plans (none = all)</legend>{plans.map(({ id, name }) => <Row key={id}><Switch showLabel label={name} checked={now.plans.includes(id)} onCheckedChange={(on) => set({ plans: on ? [...now.plans, id] : now.plans.filter((plan) => plan !== id) })} /></Row>)}</fieldset>}
    <p className="text-sm text-muted">An offer can’t be changed once it is out, only stopped. Who used it keeps it.</p>
    <button className={`${primary} w-full`} disabled={!!busy}>{busy && <Loader2 className="size-4 animate-spin" aria-hidden />}Start the offer</button></form></Dialog>;
}

function Members({ shop, reload }: { shop: Shop; reload: Reload }) {
  const [query, setQuery] = useState(""), [giving, setGiving] = useState<Member | null>(null), [gift, setGift] = useState({ plan: "", until: "" }), { busy, run } = useRun(reload), wish = query.trim().toLowerCase();
  const shown = shop.members.filter(({ name, email }) => !wish || `${name} ${email}`.toLowerCase().includes(wish)), free = shop.plans.find((plan) => plan.month === 0 && plan.state === "open");
  const status = (member: Member) => member.gift && member.status === "active" ? `Gift${member.endsAt ? ` until ${day(member.endsAt)}` : ""}` : { trialing: "Free trial", active: member.cancelling ? "Leaving" : "Paying", past_due: "Late payment", ended: "Left" }[member.status] ?? "Never paid";
  const give = (member: Member, plan: string | null, until = "") => run(member.id, () => mintRequest(`${at}/gift`, "PUT", { user: member.id, plan, until: until ? new Date(`${until}T23:59:59`).toISOString() : null }), plan ? "Given" : "Taken back");
  return <><input type="search" aria-label="Find a member" placeholder="Find a member" className={field} value={query} onChange={(event) => setQuery(event.target.value)} />
    <ul className={`${panel} divide-y divide-line/50 py-1!`}>{shown.map((member) => { const given = member.gift && member.status === "active", pays = !member.gift && ["trialing", "active", "past_due"].includes(member.status); return <li key={member.id} className="flex flex-wrap items-center gap-x-4 gap-y-1 py-3"><div className="min-w-0 flex-1"><p className="truncate font-semibold">{member.name}</p><p className="truncate text-sm text-muted">{member.email}</p></div>
      <p className="text-right text-sm"><span className="font-semibold">{given || pays ? member.planName : free?.name ?? "No plan"}</span><span className={`block ${member.status === "past_due" ? "text-warn" : "text-muted"}`}>{status(member)}{pays && member.endsAt ? `, until ${day(member.endsAt)}` : ""}</span></p>
      {given ? <button type="button" className={secondary} disabled={busy === member.id} onClick={() => void give(member, null)}>Take back</button> : !pays && <button type="button" className={secondary} onClick={() => { setGift({ plan: shop.plans.find(({ highlighted }) => highlighted)?.id ?? shop.plans[0]?.id ?? "", until: "" }); setGiving(member); }}><Gift className="size-4" aria-hidden />Give a plan</button>}</li>; })}{!shown.length && <li className="py-4 text-muted">Nobody here yet.</li>}</ul>
    {giving && <Dialog open onOpenChange={(open) => { if (!open) setGiving(null); }} title={`Give ${giving.name} a plan`}><form className="mt-2 space-y-5" onSubmit={(event) => { event.preventDefault(); void give(giving, gift.plan, gift.until).then((done) => { if (done) setGiving(null); }); }}>
      <Field label="Plan"><select className={`${field} flex items-center justify-between`} required value={gift.plan} onChange={(event) => setGift({ ...gift, plan: event.target.value })}>{shop.plans.map(({ id, name }) => <option key={id} value={id}>{name}</option>)}</select></Field><Field label="Until" hint="Empty = for good"><input type="date" className={field} value={gift.until} onChange={(event) => setGift({ ...gift, until: event.target.value })} /></Field>
      <button className={`${primary} w-full`} disabled={!!busy || !gift.plan}>Give it</button></form></Dialog>}</>;
}

function Business({ settings, reload }: { settings: Settings; reload: Reload }) {
  const [now, setNow] = useState<Settings>({ currency: "usd", age: 16, refundDays: 14, ...settings }), { busy, run } = useRun(reload);
  const set = (part: Settings) => setNow((before) => ({ ...before, ...part }));
  const line = (name: "business" | "address" | "country" | "email" | "currency" | "headline" | "text", label: string, hint = "", extra: ReactNode = null) => <div><Field label={label} hint={hint}><input className={field} value={now[name] ?? ""} onChange={(event) => set({ [name]: event.target.value })} /></Field>{extra}</div>;
  return <form className="space-y-6" onSubmit={(event) => { event.preventDefault(); void run("save", () => mintRequest(`${at}/settings`, "PUT", now), "Saved"); }}>
    <section className={`${panel} space-y-4`}><h2 className="text-lg font-bold">Who people buy from</h2><p className="text-sm text-muted">This goes into the legal pages and the footer. The law in most countries wants a real name and address here.</p>
      <div className="grid gap-4 sm:grid-cols-2">{line("business", "Business or full name")}{line("email", "Support address")}{line("address", "Postal address")}{line("country", "Country or state whose law applies")}</div></section>
    <section className={`${panel} space-y-4`}><h2 className="text-lg font-bold">Selling</h2><div className="grid gap-4 sm:grid-cols-3">{line("currency", "Currency", "usd, eur, gbp…")}<Field label="Youngest age"><input type="number" min={13} max={21} className={field} value={now.age} onChange={(event) => set({ age: Number(event.target.value) })} /></Field><Field label="Money back, days"><input type="number" min={0} max={90} className={field} value={now.refundDays} onChange={(event) => set({ refundDays: Number(event.target.value) })} /></Field></div>
      <Switch showLabel label="Let Stripe work out sales tax and VAT" checked={!!now.tax} onCheckedChange={(tax) => set({ tax })} /><p className="text-sm text-muted">Turn Stripe Tax on in its dashboard first, and register where you have to.</p></section>
    <section className={`${panel} space-y-4`}><h2 className="text-lg font-bold">Front page</h2>{line("headline", "Headline", "Empty = Mint’s own")}{line("text", "Below it", "Empty = Mint’s own")}</section>
    <button className={primary} disabled={!!busy}>{busy && <Loader2 className="size-4 animate-spin" aria-hidden />}Save</button></form>;
}

function Legal({ changed }: { changed?: Reload }) {
  const [data, setData] = useState<{ documents: Page[]; members: number } | null>(null), [error, setError] = useState(""), [open, setOpen] = useState<Page | null>(null);
  const load = useCallback(() => mintRequest<{ documents: Page[]; members: number }>("/api/admin/legal").then((next) => { setData(next); setError(""); }, (failure: unknown) => setError(says(failure))), []);
  useEffect(() => { void load(); }, [load]);
  return <><p className="rounded-2xl bg-warn/15 p-4 text-sm text-warn">These drafts are a start and no legal advice. Change what isn’t true for your Mint, and have them checked by someone who knows the law where you and your members live.</p>
    {error && <div role="alert" className={panel}><p>{error}</p><button type="button" className={`${secondary} mt-3`} onClick={() => void load()}>Try again</button></div>}
    <ul className={`${panel} divide-y divide-line/50 py-1!`}>{data?.documents.map((page) => <li key={page.kind} className="flex flex-wrap items-center gap-3 py-4"><div className="min-w-0 flex-1"><p className="font-bold">{page.title}</p><p className="text-sm text-muted">{page.version ? `Version ${page.version} since ${day(page.publishedAt!)}${page.agrees ? `. ${page.agreed} of ${data.members} members agreed` : ""}` : "Not published"}</p></div>
      {page.version && <a href={`/legal/${page.kind}`} target="_blank" rel="noreferrer" className={secondary}>Open</a>}<button type="button" className={page.version ? secondary : primary} onClick={() => setOpen(page)}>{page.version ? "Edit" : "Read and publish"}</button></li>)}</ul>
    {open && <LegalEditor page={open} close={() => setOpen(null)} saved={async () => { setOpen(null); await load(); await changed?.(); }} />}</>;
}

function LegalEditor({ page, close, saved }: { page: Page; close(): void; saved(): Promise<void> }) {
  const [text, setText] = useState(page.body ?? page.draft), [look, setLook] = useState(!page.version), [again, setAgain] = useState(true), [error, setError] = useState(""), [busy, setBusy] = useState(false);
  const save = async () => { setBusy(true); setError(""); try { await mintRequest(`/api/admin/legal/${page.kind}`, "POST", { body: text, ask: again }); await saved(); } catch (failure) { setError(says(failure)); setBusy(false); } };
  return <Dialog open onOpenChange={(open) => { if (!open) close(); }} title={page.title} className="w-[min(calc(100%-2.5rem),52rem)]!">
    {look ? <div className="mt-2 max-h-[52dvh] overflow-y-auto rounded-xl bg-bg/60 p-5"><RichText text={text} /></div> : <textarea aria-label={page.title} className={`${field} mt-2 font-mono text-sm`} rows={20} value={text} onChange={(event) => setText(event.target.value)} />}
    {page.version && page.agrees && <div className="mt-4"><Switch showLabel label="Ask everybody to agree again" checked={again} onCheckedChange={setAgain} /><p className="mt-1 text-sm text-muted">Turn it off only for typing mistakes.</p></div>}
    {error && <p role="alert" className="mt-3 text-sm text-danger">{error}</p>}
    <div className="mt-5 flex flex-wrap gap-2"><button type="button" className={`${primary} flex-1`} disabled={busy || text === page.body} onClick={() => void save()}>{busy && <Loader2 className="size-4 animate-spin" aria-hidden />}Publish{page.version ? ` version ${page.version + 1}` : ""}</button><button type="button" className={secondary} onClick={() => setLook(!look)}>{look ? "Edit" : "Preview"}</button>{page.version && text !== page.draft && <button type="button" className={secondary} onClick={() => setText(page.draft)}>Mint’s draft</button>}</div></Dialog>;
}
