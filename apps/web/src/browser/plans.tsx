// The cards people choose a plan from: on the front page, on /plans, in the settings and when something isn't included.
import { useEffect, useState } from "react";
import { Check, Loader2, Tag } from "lucide-react";
import { free, offerFor, planPoints, priceOf, sold, timeLeft, yearSaves, type Every, type Offer, type Plan } from "@mint/client/billing";

const focus = "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-mint";
/** A minute is as exact as anybody needs the end of an offer. */
export function useNow(every = 30_000) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => { const timer = window.setInterval(() => setNow(Date.now()), every); return () => window.clearInterval(timer); }, [every]);
  return now;
}

export function OfferStrip({ offer, className = "" }: { offer: Offer; className?: string }) {
  const left = timeLeft(offer.endsAt ?? "", useNow());
  if (offer.endsAt && !left) return null;
  return <p className={`flex flex-wrap items-center justify-center gap-x-3 gap-y-1 text-center text-sm font-bold ${className}`}><span className="inline-flex items-center gap-2"><Tag className="size-4 shrink-0" aria-hidden />{offer.title}</span>
    <span className="rounded-full bg-black/25 px-2.5 py-0.5 tabular-nums">{offer.percent}% off{left && `, ${left} left`}</span></p>;
}

export function EveryToggle({ every, onChange, plans }: { every: Every; onChange(every: Every): void; plans: Plan[] }) {
  const saves = Math.max(0, ...plans.map(yearSaves));
  if (!plans.some((plan) => plan.year) || !plans.some((plan) => plan.month)) return null;
  return <div role="radiogroup" aria-label="How often to pay" className="mx-auto flex w-fit rounded-full bg-black/30 p-1 ring-1 ring-white/15">{([["month", "Monthly"], ["year", "Yearly"]] as const).map(([id, label]) => <button key={id} type="button" role="radio" aria-checked={every === id} onClick={() => onChange(id)}
    className={`inline-flex min-h-11 items-center gap-2 rounded-full px-5 text-sm font-bold transition ${every === id ? "bg-white text-black" : "text-white/80 hover:text-white"} ${focus}`}>{label}
    {id === "year" && saves > 0 && <span className={`rounded-full px-2 py-0.5 text-xs ${every === id ? "bg-black text-white" : "bg-mint text-mint-ink"}`}>Save {saves}%</span>}</button>)}</div>;
}

export function PlanCards({ server, plans, offers, currency, every, trial, current, currentEvery, busy, pick }: {
  server: Parameters<typeof planPoints>[1]; plans: Plan[]; offers: Offer[]; currency: string; every: Every; trial: boolean; /** The plan this member has. */ current?: string | null; currentEvery?: Every | null; busy?: string; pick(plan: Plan, every: Every, offer?: Offer): void;
}) {
  const now = useNow(), have = plans.find(({ id }) => id === current);
  return <ul className={`grid gap-4 ${plans.length > 1 ? "md:grid-cols-2" : "mx-auto max-w-md"} ${plans.length > 2 ? "lg:grid-cols-3" : ""}`}>{plans.map((plan) => {
    // A plan that is sold one way only keeps that way whatever the switch says.
    const way: Every = sold(plan, every) ? every : every === "year" ? "month" : "year";
    const offer = have && !free(have) ? undefined : offerFor(plan, offers, now), price = priceOf(plan, way, currency, { offer, trial });
    const mine = plan.id === current && (free(plan) || currentEvery === way || !currentEvery);
    const label = mine ? "Your plan" : have && !free(have) ? plan.id === current ? `Pay ${way === "year" ? "yearly" : "monthly"}` : (plan.month ?? 0) > (have.month ?? 0) ? `Move up to ${plan.name}` : `Change to ${plan.name}` : free(plan) ? "Start for free" : trial && plan.trialDays ? `Try it free for ${plan.trialDays} days` : `Get ${plan.name}`;
    const strong = plan.highlighted;
    return <li key={plan.id} className={`relative flex flex-col rounded-3xl p-6 sm:p-7 ${strong ? "bg-gradient-to-b from-[#2fd797] to-[#0b8fb5] text-black shadow-floating" : "bg-black/25 ring-1 ring-white/15 backdrop-blur"}`}>
      <div className="flex min-h-7 items-center justify-between gap-3"><h3 className="text-xl font-extrabold tracking-tight">{plan.name}</h3>{plan.badge && <span className={`rounded-full px-3 py-1 text-xs font-bold ${strong ? "bg-black/85 text-white" : "bg-white/15"}`}>{plan.badge}</span>}</div>
      <p className={`mt-1 min-h-10 text-sm ${strong ? "text-black/75" : "text-muted"}`}>{plan.blurb}</p>
      <p className="mt-4 flex flex-wrap items-baseline gap-x-2"><span className="text-5xl font-extrabold tracking-tighter tabular-nums">{price.price}</span>{price.before && <s className={`text-lg font-bold tabular-nums ${strong ? "text-black/55" : "text-muted"}`}><span className="sr-only">instead of </span>{price.before}</s>}<span className={`text-sm font-semibold ${strong ? "text-black/75" : "text-muted"}`}>{price.per}</span></p>
      <p className={`mt-2 min-h-[3.9rem] text-sm leading-snug ${strong ? "text-black/75" : "text-muted"}`}>{price.then}</p>
      <button type="button" disabled={mine || !!busy} onClick={() => pick(plan, way, offer)} className={`mt-5 inline-flex min-h-12 items-center justify-center gap-2 rounded-full px-6 text-base font-extrabold transition active:scale-[.98] disabled:cursor-default ${mine ? "bg-white/15 text-inherit" : strong ? "bg-black text-white hover:bg-black/85" : "bg-white text-black hover:bg-white/90"} ${busy && busy !== plan.id ? "opacity-50" : ""} ${focus}`}>
        {busy === plan.id && <Loader2 className="size-4 animate-spin" aria-hidden />}{label}</button>
      <ul className="mt-6 space-y-2.5 text-[15px]">{planPoints(plan, server).map((point) => <li key={point} className="flex gap-2.5"><Check className="mt-0.5 size-5 shrink-0" strokeWidth={2.5} aria-hidden />{point}</li>)}</ul>
    </li>;
  })}</ul>;
}
