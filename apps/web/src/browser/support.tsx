import { useEffect, useMemo, useState } from "react";
import { ArrowLeft, ChevronRight, Flag, LifeBuoy, Mail, Search, Sparkles, ThumbsDown, ThumbsUp } from "lucide-react";
import { helpSearch, topics, type HelpArticle, type HelpList, type HelpPage } from "@mint/client/help";
import { mintRequest } from "./assistant";
import Link from "./link";
import { RichText } from "./rich-text";

const focus = "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-mint";
const way = `flex min-h-20 items-center gap-4 rounded-2xl bg-white/10 p-5 text-left transition hover:bg-white/15 ${focus}`;
const trouble = (failure: unknown) => failure instanceof Error ? failure.message : "The help is unavailable. Try again.";

function useLoad<T>(path: string) {
  const [state, setState] = useState<{ path: string; data?: T; error?: string }>({ path });
  const [round, setRound] = useState(0);
  useEffect(() => {
    let active = true;
    mintRequest<T>(path).then((data) => { if (active) setState({ path, data }); }, (failure: unknown) => { if (active) setState({ path, error: trouble(failure) }); });
    return () => { active = false; };
  }, [path, round]);
  return { ...(state.path === path ? state : { path }), retry: () => setRound((value) => value + 1) } as { data?: T; error?: string; retry(): void };
}

function Rows({ articles }: { articles: HelpArticle[] }) {
  return <ul className="divide-y divide-white/10 overflow-hidden rounded-2xl bg-white/[.07]">{articles.map((article) => <li key={article.slug}>
    <Link href={`/support/${article.slug}`} className={`flex min-h-16 items-center gap-3 px-5 py-3 hover:bg-white/10 ${focus}`}><span className="min-w-0 flex-1"><span className="block font-semibold">{article.title}</span><span className="block text-sm text-muted">{article.summary}</span></span>
      <ChevronRight className="size-5 shrink-0 text-muted" aria-hidden /></Link></li>)}</ul>;
}

/** Help for everybody, signed in or not. */
export function SupportPage() {
  const { data, error, retry } = useLoad<HelpList>("/api/help");
  const [query, setQuery] = useState(""), [found, setFound] = useState<{ query: string; articles: HelpArticle[] } | null>(null);
  const wish = query.trim();
  const look = (typing: boolean) => mintRequest<{ articles: HelpArticle[] }>(helpSearch(wish, typing)).then(({ articles }) => setFound({ query: wish, articles }), () => undefined);
  useEffect(() => {
    if (wish.length < 2) return;
    const timer = window.setTimeout(() => void look(true), 200);
    return () => window.clearTimeout(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [wish]);
  const groups = useMemo(() => topics(data?.articles ?? []), [data]);
  return <div className="mx-auto max-w-4xl px-5 py-12 sm:px-8 sm:py-16">
    <h1 className="text-center text-4xl font-extrabold tracking-tight sm:text-6xl">How can we help?</h1>
    <form role="search" className="relative mx-auto mt-8 max-w-2xl" onSubmit={(event) => { event.preventDefault(); if (wish) void look(false); }}>
      <Search className="pointer-events-none absolute left-5 top-1/2 size-5 -translate-y-1/2 text-black/50" aria-hidden />
      <input type="search" aria-label="Search the help" value={query} onChange={(event) => setQuery(event.target.value)} maxLength={100} placeholder="A song won’t play, crossfade, share a playlist"
        className="h-14 w-full rounded-full bg-white pl-13 pr-5 text-base text-black outline-none placeholder:text-black/50 focus:ring-4 focus:ring-mint/60" /></form>
    {error ? <div role="alert" className="mt-12 text-center"><p>{error}</p><button type="button" className="mt-3 min-h-11 rounded-full bg-white/15 px-5 font-semibold" onClick={retry}>Try again</button></div>
      : wish.length > 1 && found ? <section className="mt-10" aria-live="polite"><h2 className="mb-3 text-xl font-bold">{found.articles.length ? "This may help" : "Nothing about that yet"}</h2>
        {found.articles.length ? <Rows articles={found.articles} /> : <p className="text-muted">Try other words, or ask below. Whoever runs this Mint sees which questions had no answer.</p>}</section>
      : <div className="mt-12 space-y-10">{groups.map(({ topic, articles }) => <section key={topic}><h2 className="mb-3 text-xl font-bold">{topic}</h2><Rows articles={articles} /></section>)}</div>}
    <section className="mt-14" aria-labelledby="more-help"><h2 id="more-help" className="mb-4 text-2xl font-bold">Still stuck?</h2>
      <div className="grid gap-3 sm:grid-cols-2">
        {data?.assistant && <Link href={data.signedIn ? "/app?ask=1" : "/login?next=%2Fapp%3Fask%3D1"} className={way}><Sparkles className="size-6 shrink-0 text-mint" aria-hidden /><span><span className="block font-bold">Ask Mint</span><span className="text-sm text-muted">It knows this help and can look into your account</span></span></Link>}
        <Link href={data?.signedIn ? "/app/settings?section=about" : "/login?next=%2Fapp%2Fsettings%3Fsection%3Dabout"} className={way}><Flag className="size-6 shrink-0 text-mint" aria-hidden /><span><span className="block font-bold">Report a problem</span><span className="text-sm text-muted">It goes to whoever runs this Mint</span></span></Link>
        {data?.contact ? <a href={`mailto:${data.contact}`} className={way}><Mail className="size-6 shrink-0 text-mint" aria-hidden /><span className="min-w-0"><span className="block font-bold">Write to us</span><span className="block truncate text-sm text-muted">{data.contact}</span></span></a>
          : <div className={`${way} hover:bg-white/10`}><LifeBuoy className="size-6 shrink-0 text-mint" aria-hidden /><span><span className="block font-bold">Ask in person</span><span className="text-sm text-muted">The person who invited you runs this Mint and can reset passwords</span></span></div>}
      </div></section>
  </div>;
}

export function SupportArticle({ slug }: { slug: string }) {
  const path = `/api/help/articles/${encodeURIComponent(slug)}`;
  const { data, error, retry } = useLoad<HelpPage>(path);
  const [voted, setVoted] = useState<{ slug: string; helpful: boolean } | null>(null), [failed, setFailed] = useState("");
  const vote = (helpful: boolean) => mintRequest(path, "POST", { helpful }).then(() => { setVoted({ slug, helpful }); setFailed(""); }, (failure: unknown) => setFailed(trouble(failure)));
  const helpful = voted?.slug === slug ? voted.helpful : data?.voted ?? null;
  return <article className="mx-auto max-w-3xl px-5 py-10 sm:px-8 sm:py-14">
    <Link href="/support" className={`-ml-2 inline-flex min-h-11 items-center gap-1.5 rounded-full px-2 text-sm font-semibold text-muted hover:text-fg ${focus}`}><ArrowLeft className="size-5" aria-hidden />Help</Link>
    {error ? <div role="alert" className="mt-6"><h1 className="text-3xl font-bold">{error}</h1><button type="button" className="mt-4 min-h-11 rounded-full bg-white/15 px-5 font-semibold" onClick={retry}>Try again</button></div>
      : !data ? <div aria-label="Loading" className="mt-6 h-72 animate-pulse rounded-3xl bg-white/10" /> : <>
        <p className="mt-6 text-sm font-semibold text-mint">{data.topic}</p>
        <h1 className="mt-1 text-4xl font-extrabold tracking-tight sm:text-5xl">{data.title}</h1>
        <p className="mt-3 text-lg text-muted">{data.summary}</p>
        <RichText text={data.body} className="mt-8 text-[17px]" />
        <div className="mt-12 flex flex-wrap items-center gap-3 border-t border-white/15 pt-6"><p className="font-semibold">{helpful === null ? "Did this help?" : "Thanks for telling us."}</p>
          {[{ yes: true, label: "Yes", Icon: ThumbsUp }, { yes: false, label: "No", Icon: ThumbsDown }].map(({ yes, label, Icon }) => <button key={label} type="button" aria-pressed={helpful === yes} onClick={() => void vote(yes)}
            className={`inline-flex min-h-11 items-center gap-2 rounded-full px-4 text-sm font-bold ${helpful === yes ? "bg-mint text-mint-ink" : "bg-white/10 hover:bg-white/20"} ${focus}`}><Icon className="size-4" aria-hidden />{label}</button>)}
          {failed && <p role="alert" className="text-sm text-danger">{failed}</p>}</div>
        {!!data.more.length && <section className="mt-10"><h2 className="mb-3 text-xl font-bold">More about this</h2><Rows articles={data.more} /></section>}</>}
  </article>;
}
