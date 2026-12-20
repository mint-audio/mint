/** Plans, prices and what a plan leaves out, the same on the web and in the app. The server decides; this only words it. */
/** Mint's own, and any a plugin brings, by its name. */
export type Perk = string;
export type PerkInfo = { id: Perk; name: string; /** Why somebody would want it. */ pitch: string };
/** What the plugins of a server bring. Missing from a server where singing was still built in. */
type Extra = { extra?: readonly PerkInfo[] };
export type Quality = "small" | "standard" | "best";
export type Every = "month" | "year";
export type Plan = {
  id: string; name: string; blurb: string; badge: string; points: string[]; quality: Quality; perks: Partial<Record<Perk, boolean>>;
  /** In cents; null where it isn't sold that way, 0 for a free plan. */ month: number | null; year: number | null; trialDays: number; highlighted: boolean;
};
export type Offer = { code: string; title: string; percent: number; /** Null for the first payment only. */ months: number | null; plans: string[]; audience: "all" | "back" | "stay" | "code"; endsAt: string | null };
export type Billing = {
  /** Billing is on in the launcher, whether or not anything is sold yet. */ available: boolean;
  selling: boolean; test: boolean; currency: string; /** Was here before anything was sold, or runs this Mint. */ everything: boolean;
  plan: string | null; locked: boolean; quality: Quality; perks: Partial<Record<Perk, boolean>>; paying: boolean; /** May still try a plan for free. */ trial: boolean;
  membership: { plan: string | null; name: string | null; status: "trialing" | "active" | "past_due" | "ended"; gift: boolean; every: Every | null; cents: number | null; endsAt: string | null; cancelling: boolean } | null;
  plans: Plan[]; offers: Offer[];
} & Extra;
export type Stats = Record<"songs" | "artists" | "hours" | "plays" | "playlists" | "listening", number>;
export type LegalPage = { kind: string; title: string; version: number; publishedAt: string };
export type Missing = { kind: string; title: string; version: number; /** Agreed to an older version before. */ changed: boolean };
/** What people agree to when they join. The other pages are only there to read. */
export const toAgree = <T extends { kind: string }>(pages: T[]) => pages.filter(({ kind }) => kind === "terms" || kind === "privacy");
/** What this server offers beyond the basics. */
export type Can = Record<"free" | "mix" | "dj" | "stations" | "android" | "windows", boolean>;
export type PublicHome = { stats: Stats; selling: boolean; test: boolean; currency: string; headline: string; text: string; business: string; plans: Plan[]; offers: Offer[]; legal: LegalPage[];
  /** Missing from older servers, which then show only what every Mint has. */ can?: Can } & Extra;

const PERKS: readonly PerkInfo[] = [
  { id: "downloads", name: "Download songs to your phone", pitch: "Keep playing on a plane, in the subway and where there is no signal." },
  { id: "mix", name: "Mixes that blend song into song", pitch: "Mint cuts your songs together like a DJ, with one tap." },
  { id: "videos", name: "Music videos", pitch: "Switch a song to its video while it plays." },
  { id: "assistant", name: "Ask Mint to do it for you", pitch: "Say what you want, and get the playlist, mix or theme." },
];
const SING: PerkInfo = { id: "sing", name: "Turn the singer down and sing yourself", pitch: "Any song becomes karaoke, with the words on screen." };
/** Everything a plan of this server may leave out. */
export const perksOf = ({ extra = [SING] }: Extra): PerkInfo[] => PERKS.flatMap((perk) => perk.id === "videos" ? [...extra, perk] : [perk]);
const SOUND: Record<Quality, string> = { small: "Data-saving sound", standard: "Good sound, 128 kbit/s", best: "Best sound, the original recording" };
export const qualityName = (quality: Quality) => SOUND[quality];

export function money(cents: number, currency: string) {
  const whole = cents % 100 === 0;
  try { return new Intl.NumberFormat(undefined, { style: "currency", currency, minimumFractionDigits: whole ? 0 : 2, maximumFractionDigits: 2 }).format(cents / 100); }
  catch { return `${(cents / 100).toFixed(2)} ${currency.toUpperCase()}`; }
}

export const free = (plan: Plan) => plan.month === 0;
export const sold = (plan: Plan, every: Every) => free(plan) || plan[every] !== null;
/** What the year saves next to twelve months, in whole percent. */
export const yearSaves = (plan: Plan) => plan.month && plan.year ? Math.max(0, Math.floor(100 * (1 - plan.year / (plan.month * 12)))) : 0;

/** Everything on a plan's card: the sound, what is included, and the lines whoever runs this Mint wrote. */
export const planPoints = (plan: Plan, server: Extra) => [qualityName(plan.quality), ...perksOf(server).filter(({ id }) => plan.perks[id]).map(({ name }) => name), ...plan.points];

/** The best offer somebody can use for a plan right now. */
export function offerFor(plan: Plan, offers: readonly Offer[], now = Date.now()) {
  return offers.filter((offer) => !free(plan) && offer.audience !== "stay" && (!offer.plans.length || offer.plans.includes(plan.id)) && (!offer.endsAt || Date.parse(offer.endsAt) > now)).sort((a, b) => b.percent - a.percent)[0];
}

/** The price next to a plan, and everything that happens to it later. What isn't said here isn't charged either. */
export function priceOf(plan: Plan, every: Every, currency: string, { offer, trial = false }: { offer?: Offer; trial?: boolean } = {}) {
  if (free(plan)) return { price: money(0, currency), per: "", before: undefined, then: "Free for as long as you like" };
  const cents = plan[every] ?? 0, full = money(cents, currency), per = every === "year" ? "a year" : "a month";
  const now = offer ? money(Math.round(cents * (100 - offer.percent) / 100), currency) : full;
  const later = !offer ? "" : every === "year" ? `for the first year, then ${full} a year` : offer.months && offer.months > 1 ? `for ${offer.months} months, then ${full} a month` : `for the first month, then ${full} a month`;
  const days = trial && plan.trialDays > 0 ? `${plan.trialDays} days free, then ${now} ${per}` : "";
  return { price: now, per, before: offer ? full : undefined, then: [days || (later ? `${now} ${later}` : ""), days && later ? later.replace(/^for/, "That price is for") : "", "Cancel any time"].filter(Boolean).join(". ") };
}

/** "2 days 4 hours", or "3 hours 12 minutes" on the last day. */
export function timeLeft(end: string, now = Date.now()) {
  const minutes = Math.floor((Date.parse(end) - now) / 60_000);
  if (!(minutes > 0)) return "";
  const part = (count: number, name: string) => count ? `${count} ${name}${count === 1 ? "" : "s"}` : "";
  const days = Math.floor(minutes / 1440), hours = Math.floor(minutes % 1440 / 60);
  return [part(days, "day"), part(hours, "hour"), days ? "" : part(minutes % 60, "minute")].filter(Boolean).slice(0, 2).join(" ");
}

/** The cheapest plan that has something, to show first when it is missing. */
export const planWith = (plans: readonly Plan[], perk: string) => plans.filter((plan) => !free(plan) && (perk === "listen" || perk === "best" ? perk === "listen" || plan.quality === "best" : plan.perks[perk]))
  .sort((a, b) => (a.month ?? (a.year ?? 0) / 12) - (b.month ?? (b.year ?? 0) / 12))[0];

/** One line about where a membership stands. */
export function membershipLine({ membership: has, currency, everything, locked }: Billing) {
  const day = (at: string) => new Date(at).toLocaleDateString(undefined, { day: "numeric", month: "long", year: "numeric" });
  if (has && has.status !== "ended") {
    const price = has.cents !== null && has.every ? `${money(has.cents, currency)} a ${has.every}` : "";
    if (has.gift) return has.endsAt ? `A gift until ${day(has.endsAt)}` : "A gift";
    if (has.status === "past_due") return "Your last payment didn’t go through";
    if (!has.endsAt) return price;
    if (has.cancelling) return `Ends on ${day(has.endsAt)}. Nothing more is charged.`;
    return has.status === "trialing" ? `Free until ${day(has.endsAt)}, then ${price}` : `${price}. Renews on ${day(has.endsAt)}.`;
  }
  if (everything) return "Everything in Mint is included";
  return locked ? "Choose a plan to start listening" : "Free";
}
