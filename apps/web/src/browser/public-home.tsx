// The front page. It shows what Mint does and how much there is to hear, never what anybody has in their library.
import { useEffect, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { ArrowRight, Check, Heart, Pause, SkipBack, SkipForward, Sparkles, Users } from "lucide-react";
import type { Can, Every, Plan, PublicHome as Shown } from "@mint/client/billing";
import { free, priceOf } from "@mint/client/billing";
import { coverFrom } from "@mint/client/stations";
import { THEMES } from "@mint/client/theme";
import credits from "../../public/landing/credits.json";
import { HostLogo } from "@/components/app/host/host-ui";
import { MintCover } from "@/components/app/mint-cover";
import { mintRequest } from "./assistant";
import type { BrowserUser } from "./auth-api";
import Link from "./link";
import { navigate } from "./navigation";
import { EveryToggle, OfferStrip, PlanCards } from "./plans";

let shown: Shown | null = null;
const watchers = new Set<() => void>();
const load = (seen?: "home" | "plans") => mintRequest<Shown>(`/api/public/home${seen ? `?seen=${seen}` : ""}`).then((next) => { shown = next; for (const watcher of watchers) watcher(); }, () => undefined);
const watch = (watcher: () => void) => { watchers.add(watcher); if (!shown) void load(); return () => { watchers.delete(watcher); }; };
/** The numbers, plans and offers everybody may see. */
export const usePublicHome = () => useSyncExternalStore(watch, () => shown, () => shown);

/** Made-up covers drawn by Mint: the page shows the look without showing anyone's library. */
const covers = [["Late Night Drive", 9], ["Sunday Slow", 0], ["Fresh Finds", 6], ["Golden Hour", 4], ["Deep Focus", 3], ["Dance Floor", 13], ["Rainy Day", 5], ["Throwback Mix", 8], ["Morning Run", 10], ["Soft Static", 2], ["City Lights", 7], ["Warm Vinyl", 11]]
  .map(([title, look]) => coverFrom(look as number, title as string, "Mixtape"));
const words = ["Streetlights hum a tune we know", "Turn it up and take it slow", "Every window wants to sing", "Hold the night and let it ring"];
const focus = "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-white";
const big = `inline-flex min-h-14 items-center justify-center gap-2 rounded-full px-7 text-lg font-extrabold transition hover:scale-[1.03] active:scale-[.98] motion-reduce:transition-none ${focus}`;
/** Heights that look like music and are the same every time. */
const wave = (count: number, seed: number) => Array.from({ length: count }, (_, at) => 24 + Math.abs(Math.sin(at * .7 + seed) * 44 + Math.sin(at * .23 + seed * 2) * 32));

function Wave({ count, seed, className, shape }: { count: number; seed: number; className: string; shape?: (at: number) => number }) {
  return <div aria-hidden className={`flex items-center gap-px sm:gap-[3px] ${className}`}>{wave(count, seed).map((height, at) => <span key={at} className="min-w-0 flex-1 rounded-full bg-current" style={{ height: `${height * (shape?.(at / count) ?? 1)}%` }} />)}</div>;
}

/** Counts up once when it comes into view, then follows the real number. */
function Count({ value }: { value: number }) {
  const [now, setNow] = useState(0), box = useRef<HTMLSpanElement>(null), from = useRef(0);
  useEffect(() => {
    let frame = 0;
    if (matchMedia("(prefers-reduced-motion: reduce)").matches) { frame = requestAnimationFrame(() => setNow(value)); return () => cancelAnimationFrame(frame); }
    const watcher = new IntersectionObserver(([entry]) => {
      if (!entry?.isIntersecting) return;
      watcher.disconnect();
      const start = performance.now(), begin = from.current;
      const tick = (at: number) => { const part = Math.min(1, (at - start) / 1400); from.current = Math.round(begin + (value - begin) * (1 - (1 - part) ** 4)); setNow(from.current); if (part < 1) frame = requestAnimationFrame(tick); };
      frame = requestAnimationFrame(tick);
    });
    if (box.current) watcher.observe(box.current);
    return () => { watcher.disconnect(); cancelAnimationFrame(frame); };
  }, [value]);
  return <span ref={box} className="tabular-nums">{now.toLocaleString()}</span>;
}

function Player() {
  return <div aria-hidden className="relative mx-auto h-[30rem] w-full max-w-xl sm:h-[36rem]">
    <div className="land-wall absolute inset-0 grid rotate-6 grid-cols-3 gap-4 overflow-hidden opacity-80">{[0, 1, 2].map((column) => <div key={column} className="flex h-max flex-col">{[0, 1].map((round) => covers.slice(column * 4, column * 4 + 4).map((cover) => <div key={`${round}${cover.title}`} className="pb-4"><MintCover cover={cover} className="rounded-2xl shadow-floating" /></div>))}</div>)}</div>
    <div className="absolute inset-x-6 top-1/2 -translate-y-1/2 rounded-[2rem] bg-black/55 p-5 shadow-floating ring-1 ring-white/20 backdrop-blur-2xl sm:inset-x-14 sm:p-6">
      <div className="flex items-center gap-4"><MintCover cover={covers[0]!} className="size-20 shrink-0 rounded-2xl" /><div className="min-w-0 flex-1"><p className="truncate text-xl font-extrabold tracking-tight">Late Night Drive</p><p className="text-sm text-white/70">A mix made for you</p></div><Heart className="size-6 fill-mint text-mint" /></div>
      <div className="land-words mt-5 space-y-1.5 text-[1.35rem] font-extrabold leading-tight tracking-tight sm:text-2xl">{words.map((line, at) => <p key={line} style={{ "--n": at } as React.CSSProperties}>{line}</p>)}</div>
      <div className="land-bars mt-5 flex h-10 items-end gap-1 text-mint">{wave(36, 3).map((height, at) => <i key={at} className="flex-1 rounded-full bg-current" style={{ height: `${height}%`, "--n": at } as React.CSSProperties} />)}</div>
      <div className="mt-4 flex items-center justify-center gap-7"><SkipBack className="size-6 fill-white" /><span className="grid size-14 place-items-center rounded-full bg-white text-black"><Pause className="size-6 fill-black" /></span><SkipForward className="size-6 fill-white" /></div>
    </div>
  </div>;
}

/** Two songs, one after the other, with the place where they become one. */
function MixPicture() {
  return <div aria-hidden className="relative mt-8 space-y-3 sm:mt-12"><div className="relative h-20 w-[64%] overflow-hidden rounded-2xl bg-black/35 px-3 sm:h-28"><Wave count={72} seed={2} className="h-full text-white" shape={(at) => at > .72 ? Math.max(.08, 1 - (at - .72) * 3.4) : 1} /></div>
    <div className="relative ml-auto h-20 w-[58%] overflow-hidden rounded-2xl bg-black/35 px-3 sm:h-28"><Wave count={64} seed={5} className="h-full text-mint" shape={(at) => at < .35 ? Math.max(.08, at * 2.7) : 1} /></div>
    <div className="absolute inset-y-0 left-[42%] w-[22%] rounded-2xl bg-white/15 ring-1 ring-white/40" /><span className="absolute left-[53%] top-full mt-3 -translate-x-1/2 whitespace-nowrap rounded-full bg-white px-3 py-1 text-xs font-bold text-black">16 beats together</span>
    <i className="land-head absolute -inset-y-3 w-0.5 rounded-full bg-white shadow-[0_0_12px_white]" /></div>;
}

/** A picture of Mint itself, taken by scripts/screenshots. */
const Shot = ({ name, width, height, alt, className }: { name: string; width: number; height: number; alt: string; className: string }) =>
  <img src={`/assets/landing-${name}.webp`} width={width} height={height} alt={alt} loading="lazy" decoding="async" className={`h-auto shadow-floating ring-1 ring-white/20 ${className}`} />;

/** Their licenses ask to name the artists of the music that the pictures show. */
function PictureCredits() {
  return <details className="mt-6 text-sm text-white/75"><summary className={`inline-flex min-h-11 cursor-pointer items-center rounded-lg underline underline-offset-4 ${focus}`}>Music in the pictures</summary>
    <ul className="mt-2 grid gap-x-8 gap-y-1 sm:grid-cols-2">{credits.albums.map(({ title, artist, license, licenseUrl, link }) => <li key={link}><a href={link} target="_blank" rel="noreferrer" className="inline-block py-1 font-semibold text-white hover:underline">{title}</a> by {artist}, <a href={licenseUrl} target="_blank" rel="noreferrer" className="inline-block py-1 hover:underline">{license}</a></li>)}</ul>
  </details>;
}

/** Stations to pick from, drawn by Mint like the other covers. */
const moods = [["Chill", 1], ["Focus", 3], ["Workout", 13]].map(([title, look]) => coverFrom(look as number, title as string, "Station"));

const tile = "land-rise relative isolate flex min-h-72 flex-col overflow-hidden rounded-[2rem] p-7 sm:p-9";
const Tile = ({ className = "", style, title, text, children }: { className?: string; style?: React.CSSProperties; title: string; text: string; children?: ReactNode }) => <li className={`${tile} ${className}`} style={style}><h3 className="max-w-md text-3xl font-extrabold leading-[1.05] tracking-tight sm:text-4xl">{title}</h3><p className="mt-3 max-w-sm font-medium opacity-80">{text}</p>{children}</li>;
/** How wide each of `count` tiles is on six columns, so that every row is full: threes, with pairs where three doesn't fit. */
export const tileSpans = (count: number) => Array.from({ length: count }, (_, at) =>
  count % 3 === 2 ? at < 2 ? "lg:col-span-3" : "lg:col-span-2" : count % 3 === 1 && at >= count - 4 ? "lg:col-span-3" : "lg:col-span-2");

export function PublicHome({ user }: { user: BrowserUser | null }) {
  const home = usePublicHome();
  useEffect(() => { void load("home"); const timer = window.setInterval(() => { if (document.visibilityState === "visible") void load(); }, 30_000); return () => window.clearInterval(timer); }, []);
  const selling = !!home?.selling, paid = home?.plans.filter((plan) => !free(plan)) ?? [], best = paid.find(({ highlighted }) => highlighted) ?? paid[0], trial = Math.max(0, ...paid.map(({ trialDays }) => trialDays));
  const href = user ? "/app" : selling ? "/plans" : "/request-access";
  const call = user ? "Open your music" : selling ? trial ? `Try it free for ${trial} days` : "See the plans" : "Request access";
  const start = <Link href={href} className={`${big} bg-white text-black`}>{call}<ArrowRight aria-hidden className="size-5" /></Link>;
  // A handful of songs is no number to show off with.
  const stats = home && home.stats.songs >= 20 ? ([["songs", "songs"], ["artists", "artists"], ["hours", "hours of music"], ["plays", "plays this week"]] as const).filter(([key]) => home.stats[key] > 0) : [];
  // An older server doesn't say, so only what every Mint has is shown.
  const can = (what: keyof Can) => !!home?.can?.[what];
  const features = [
    { title: "Turn the singer down", text: "Follow the words full screen and slide the voice away. Your turn.", className: "text-black", style: { background: "linear-gradient(150deg,#ffd166,#ff7a59)" },
      children: <div aria-hidden className="mt-auto space-y-3 pt-10"><p className="text-3xl font-extrabold leading-tight tracking-tight">Every window <span className="opacity-35">wants to sing</span></p><div className="flex items-center gap-3 text-sm font-bold"><span>Singer</span><span className="relative h-2 flex-1 rounded-full bg-black/20"><i className="absolute inset-y-0 left-0 w-1/4 rounded-full bg-black" /><i className="absolute left-1/4 top-1/2 size-5 -translate-x-1/2 -translate-y-1/2 rounded-full bg-black" /></span></div></div> },
    { title: "One queue, all friends", text: "Start a Jam. Everybody adds songs, next to you or far away. Friends can join without an account.", className: "bg-gradient-to-br from-[#0f9d6b] to-[#0b5f8f]",
      children: <div aria-hidden className="mt-auto flex pt-8 [&>*+*]:-ml-3">{["#ffd166", "#ff7a59", "#c0399f", "#5b2be0"].map((color) => <span key={color} className="grid size-14 place-items-center rounded-full ring-4 ring-[#0d7c7d]" style={{ background: color }}><Users className="size-6 text-black/70" /></span>)}</div> },
    can("mix") && { title: "Songs that run into each other", text: "Mint listens to beat and key, and puts your songs together like a DJ would. Press one button, or move every detail yourself.", className: "bg-gradient-to-br from-[#5b2be0] to-[#c0399f] pb-16",
      children: <MixPicture /> },
    can("stations") && { title: "A station for every mood", text: "Pick a genre or a mood and just listen. They refresh by themselves.", className: "bg-gradient-to-br from-[#ff5d8f] to-[#8b1e5a]",
      children: <div aria-hidden className="mt-auto grid grid-cols-3 gap-3 pt-8">{moods.map((cover) => <MintCover key={cover.title} cover={cover} className="rounded-2xl shadow-floating" />)}</div> },
    { title: "Looks like you", text: `${THEMES.length} themes that change everything, or make your own.`, className: "bg-[#10151a] ring-1 ring-white/15",
      children: <div aria-hidden className="mt-auto grid grid-cols-4 gap-2 pt-8">{THEMES.slice(0, 8).map(({ id, theme }) => <span key={id} className="flex aspect-square items-end overflow-hidden p-2" style={{ background: theme.colors.bg, borderRadius: `${14 * theme.roundness}px`, boxShadow: `inset 0 0 0 1px ${theme.colors.line}` }}><i className="h-2 w-full rounded-full" style={{ background: theme.colors.accent }} /></span>)}</div> },
  ].filter((feature) => !!feature);
  const spans = tileSpans(features.length);
  const sources = [
    { title: "Your own files", text: "Played just as they are. Mint never changes them." },
    ...can("free") ? [{ title: "Free music", text: "Songs whose artists let everybody copy them. Each one shows its license and who made it." }] : [],
    { title: "Any other source", text: "Whoever runs a Mint can add more with a plugin." },
  ];
  const places = ["In any browser", ...can("android") ? ["On Android, also offline"] : [], ...can("windows") ? ["On Windows"] : []];
  const offer = home?.offers.find(({ endsAt }) => endsAt) ?? home?.offers[0];
  return <div className="overflow-x-clip">
    {selling && !user && offer && <Link href="/plans" className={`block bg-gradient-to-r from-[#e0408f] to-[#8b3df0] px-4 py-3 text-white ${focus}`}><OfferStrip offer={offer} /></Link>}
    <section aria-labelledby="public-title" className="mx-auto grid max-w-7xl items-center gap-10 px-5 pb-16 pt-12 sm:px-8 lg:min-h-[44rem] lg:grid-cols-[1.1fr_1fr] lg:pt-6">
      <div>
        {!!home?.stats.listening && <p className="mb-6 inline-flex items-center gap-3 rounded-full bg-black/25 px-4 py-2 text-sm font-bold"><i aria-hidden className="land-live size-2 rounded-full bg-mint" />{home.stats.listening} listening right now</p>}
        <h1 id="public-title" className="text-balance text-6xl font-extrabold leading-[.95] tracking-[-.045em] sm:text-8xl">{home?.headline || "Press play. Stay a while."}</h1>
        <p className="mt-7 max-w-lg text-xl leading-relaxed text-white/85">{home?.text || `This is Mint, a music server somebody runs for the people they like. Play what’s here, sing along, and ${can("dj") ? "let the DJ pick what comes next" : "listen together"}.`}</p>
        <div className="mt-9 flex flex-wrap items-center gap-3">{start}{!user && <Link href="/login" className={`${big} bg-white/15 backdrop-blur hover:bg-white/25`}>Sign in</Link>}</div>
        {!user && best && <p className="mt-5 text-sm text-white/75">{best.name}: {priceOf(best, best.month ? "month" : "year", home!.currency, { trial: true }).then}.</p>}
      </div>
      <Player />
    </section>
    {!!stats.length && <section aria-label="Mint in numbers" className="border-y border-white/15 bg-black/20"><dl className="mx-auto grid max-w-7xl grid-cols-2 gap-x-6 gap-y-8 px-5 py-10 sm:px-8 lg:grid-cols-4">{stats.map(([key, label]) => <div key={key} className="flex flex-col-reverse"><dt className="mt-1 font-semibold text-white/75">{label}</dt><dd className="text-5xl font-extrabold tracking-tighter sm:text-6xl"><Count value={home!.stats[key]} /></dd></div>)}</dl></section>}

    <section aria-labelledby="public-sources" className="mx-auto max-w-7xl px-5 pt-20 sm:px-8 sm:pt-28">
      <div className="land-rise grid items-center gap-10 rounded-[2rem] bg-gradient-to-br from-[#1c6b8f] to-[#163a5c] p-7 sm:p-10 lg:grid-cols-[1fr_1.1fr]">
        <div><h2 id="public-sources" className="text-balance text-4xl font-extrabold leading-[1.02] tracking-tight sm:text-6xl">Music from anywhere.</h2>
          <p className="mt-4 max-w-lg text-lg font-medium text-white/85">Mint plays the files on its own server. Plugins find the rest, so one search looks everywhere.</p></div>
        <Shot name="web-search" width={1440} height={900} className="w-full rounded-2xl" alt="A search in Mint: the best match, more songs and their artists." />
        <ul className={`grid gap-4 lg:col-span-2 ${sources.length === 3 ? "sm:grid-cols-3" : "sm:grid-cols-2"}`}>{sources.map(({ title, text }) => <li key={title} className="rounded-3xl bg-black/25 p-6"><h3 className="text-2xl font-extrabold tracking-tight">{title}</h3><p className="mt-2 font-medium text-white/80">{text}</p></li>)}</ul>
      </div>
    </section>

    <section aria-labelledby="public-features" className="mx-auto max-w-7xl px-5 py-20 sm:px-8 sm:py-28">
      <h2 id="public-features" className="max-w-3xl text-balance text-4xl font-extrabold leading-[1.02] tracking-tight sm:text-6xl">More than a list of songs.</h2>
      <ul className="mt-10 grid gap-5 lg:grid-cols-6">
        {can("dj") && <Tile className="text-white lg:col-span-6" style={{ background: "linear-gradient(150deg,#0b58b8,#0bb38a)" }} title="A DJ of your own" text="It picks what comes next, says why, and changes its mind when you do."><HostLogo className="pointer-events-none absolute -bottom-20 -right-16 -z-10 size-60 sm:-bottom-16 sm:-right-12 sm:size-72" ring="#ffffffd9" /></Tile>}
        {features.map(({ title, text, className, style, children }, at) => <Tile key={title} className={`${className} ${spans[at]}`} style={style} title={title} text={text}>{children}</Tile>)}
      </ul>
    </section>

    <section aria-labelledby="public-places" className="mx-auto max-w-7xl px-5 pb-8 sm:px-8">
      <div className="land-rise rounded-[2rem] bg-gradient-to-br from-[#3a2a7a] to-[#1b1638] p-7 sm:p-10">
        <div className="grid items-center gap-10 lg:grid-cols-[1fr_1.4fr]">
          <div><h2 id="public-places" className="text-balance text-4xl font-extrabold leading-[1.02] tracking-tight sm:text-6xl">Take it with you.</h2>
            <p className="mt-4 max-w-lg text-lg font-medium text-white/85">Start on your phone and go on at your desk, right where you left off.</p>
            <ul className="mt-8 flex flex-wrap gap-3">{places.map((place) => <li key={place} className="flex min-h-11 items-center gap-2 rounded-full bg-white/15 px-5 font-bold"><Check aria-hidden className="size-4 text-mint" />{place}</li>)}</ul></div>
          <div className="relative pb-8 pr-6 sm:pr-10">
            <Shot name="web-home" width={1440} height={900} className="w-full rounded-2xl" alt="Mint’s home page in a browser: playlists, what was played lately and mixes made for you." />
            <Shot name="app-now-playing" width={780} height={1688} className="absolute bottom-0 right-0 w-[24%] rounded-xl sm:rounded-2xl" alt="The player in Mint’s phone app, with the cover of the song." />
          </div>
        </div>
        <PictureCredits />
      </div>
    </section>

    {selling && <PlansSection home={home!} user={user} />}
    <section className="mx-auto max-w-7xl px-5 pb-28 pt-16 text-center sm:px-8">
      <h2 className="text-5xl font-extrabold tracking-tighter sm:text-8xl">Come listen.</h2>
      <p className="mx-auto mt-5 max-w-md text-lg text-white/85">{user ? "Pick up where you left off." : selling ? "It takes a minute, and you can leave whenever you want." : "Ask for an account, and whoever runs this Mint lets you in."}</p>
      <div className="mt-9">{start}</div>
    </section>
  </div>;
}

function PlansSection({ home, user, heading: Heading = "h2" }: { home: Shown; user: BrowserUser | null; heading?: "h1" | "h2" }) {
  const [every, setEvery] = useState<Every>("year");
  const pick = (plan: Plan, way: Every) => navigate(`${user ? "/app/plan" : "/request-access"}?${new URLSearchParams({ pick: plan.id, every: way })}`);
  const anyTrial = home.plans.some(({ trialDays }) => trialDays > 0);
  return <section id="plans" aria-labelledby="plans-title" className="mx-auto max-w-7xl px-5 py-16 sm:px-8"><Heading id="plans-title" className="text-balance text-center text-4xl font-extrabold tracking-tight sm:text-6xl">Pick your sound.</Heading>
    <p className="mx-auto mt-4 max-w-lg text-center text-lg text-white/80">{anyTrial ? "Try it first. You see the day it starts to cost something before you begin." : "Change or cancel whenever you want."}</p>
    <div className="mt-8 space-y-8"><EveryToggle every={every} onChange={setEvery} plans={home.plans} /><PlanCards server={home} plans={home.plans} offers={home.offers} currency={home.currency} every={every} trial pick={pick} /></div>
    <ul className="mx-auto mt-10 flex max-w-3xl flex-wrap justify-center gap-x-8 gap-y-3 text-sm font-semibold text-white/85">{["Cancel in two clicks", "No ads, ever", "Secure payment with Stripe", "Your data is yours to take"].map((line) => <li key={line} className="flex items-center gap-2"><Check className="size-4 text-mint" aria-hidden />{line}</li>)}</ul>
    <div className="mx-auto mt-16 max-w-3xl divide-y divide-white/15 border-y border-white/15">{[
      ["When do I pay?", anyTrial ? "On the day your free trial ends, which you see before you start. Cancel before that and you pay nothing." : "When you start, and again every month or year until you cancel."],
      ["How do I cancel?", "Settings, Your plan, Cancel. No phone call, no message. You keep your plan until the time you paid for is over."],
      ["Can I change my plan later?", "Yes, any time. You see the exact price before you confirm, and what is left of your old plan counts."],
      ["What happens to my playlists if I stop?", "They stay. You can also save everything as a file, or delete your account with all of it."],
    ].map(([question, answer]) => <details key={question} className="group py-5"><summary className={`flex min-h-11 cursor-pointer list-none items-center justify-between gap-4 text-lg font-bold [&::-webkit-details-marker]:hidden ${focus}`}>{question}<span aria-hidden className="text-2xl font-normal transition-transform group-open:rotate-45">+</span></summary><p className="mt-2 max-w-2xl leading-relaxed text-white/80">{answer}</p></details>)}</div>
  </section>;
}

/** /plans: only the plans, for whoever has seen enough. */
export function PlansPage({ user }: { user: BrowserUser | null }) {
  const home = usePublicHome();
  useEffect(() => { void load("plans"); }, []);
  if (!home) return <div role="status" aria-label="Loading the plans" className="mx-auto my-16 h-96 max-w-5xl animate-pulse rounded-3xl bg-white/10" />;
  if (!home.selling) return <div className="mx-auto max-w-xl px-5 py-24 text-center"><Sparkles className="mx-auto size-10 text-mint" aria-hidden /><h1 className="mt-5 text-4xl font-extrabold tracking-tight">This Mint is free.</h1><p className="mt-3 text-muted">It is for the people its owner invites.</p><Link href={user ? "/app" : "/request-access"} className={`${big} mt-8 bg-white text-black`}>{user ? "Open Mint" : "Request access"}</Link></div>;
  const offer = home.offers.find(({ endsAt }) => endsAt) ?? home.offers[0];
  return <>{offer && <div className="bg-gradient-to-r from-[#e0408f] to-[#8b3df0] px-4 py-3 text-white"><OfferStrip offer={offer} /></div>}<PlansSection home={home} user={user} heading="h1" /></>;
}

/** Where a payment that began in the app ends. The app sees the change when it comes back to the front. */
export function PlansDone() {
  return <div className="mx-auto max-w-xl px-5 py-24 text-center"><Check className="mx-auto size-16 rounded-full bg-mint p-3 text-mint-ink" strokeWidth={3} aria-hidden /><h1 className="mt-6 text-4xl font-extrabold tracking-tight">Back to the music.</h1><p className="mt-3 text-muted">You can close this page. Your plan is up to date when you open the app again.</p><a href="mint://app/plan" className={`${big} mt-8 bg-white text-black`}>Open the app</a></div>;
}
