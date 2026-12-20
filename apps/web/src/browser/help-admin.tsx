import { useCallback, useEffect, useState, type FormEvent } from "react";
import { LifeBuoy, Loader2, Pencil, Plus, Sparkles, ThumbsDown, ThumbsUp, X } from "lucide-react";
import type { HelpArticle, HelpPage } from "@mint/client/help";
import { Dialog, Switch } from "@/components/ui/interactive";
import { useToast } from "@/components/ui/toast";
import { mintRequest } from "./assistant";
import type { BrowserUser } from "./auth-api";
import Link from "./link";
import { RichText } from "./rich-text";
import { AdminHeader, Field, field, panel, primary, secondary } from "./stations-admin/shared";

type Votes = { up: number; down: number };
type Own = { slug: string; title: string; summary: string; topic: string; body: string; published: boolean };
type Overview = { own: (Own & Votes)[]; shipped: (HelpArticle & Votes)[]; gaps: { question: string; times: number }[]; assistant: boolean };
type Draft = Own & { /** Already has an address. */ known: boolean; answers?: string };
const at = "/api/admin/help";
const says = (failure: unknown) => failure instanceof Error ? failure.message : "That didn’t work. Try again.";
const slugOf = (title: string) => title.toLowerCase().normalize("NFKD").replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 60).replace(/-+$/, "");
const blank: Draft = { slug: "", title: "", summary: "", topic: "Start here", body: "", published: true, known: false };

/** What members look for and don't find, and the articles that answer it. */
export function BrowserHelpAdmin({ user }: { user: BrowserUser }) {
  const { showToast } = useToast();
  const [data, setData] = useState<Overview | null>(null), [error, setError] = useState(""), [draft, setDraft] = useState<Draft | null>(null), [busy, setBusy] = useState("");
  const load = useCallback(() => mintRequest<Overview>(at).then((next) => { setData(next); setError(""); }, (failure: unknown) => setError(says(failure))), []);
  useEffect(() => { if (user.role === "admin") void load(); }, [load, user.role]);
  if (user.role !== "admin") return <p role="status" className="text-muted">An administrator account is required for this page.</p>;
  const run = async (key: string, work: () => Promise<unknown>) => { setBusy(key); try { await work(); } catch (failure) { showToast(says(failure), "error"); } finally { setBusy(""); } };
  const write = (question: string) => run(question, async () => {
    const made = await mintRequest<Partial<Own>>(`${at}/draft`, "POST", { question });
    setDraft({ ...blank, ...made, slug: slugOf(made.slug || made.title || question), published: false, answers: question });
  });
  const edit = (article: HelpArticle) => run(article.slug, async () => { const page = await mintRequest<HelpPage>(`/api/help/articles/${article.slug}`); setDraft({ ...blank, ...page, slug: article.slug, published: true, known: true }); });
  const drop = (path: string, done: string) => run(path, async () => { await mintRequest(`${at}/${path}`, "DELETE"); showToast(done, "success"); await load(); });
  return <section className="mx-auto max-w-5xl space-y-6 pb-10">
    <AdminHeader icon={LifeBuoy} title="Help" description="Articles come with Mint and follow its updates and settings. Add your own, or replace one."
      actions={<><Link href="/support" className={secondary}>Open the help</Link><button type="button" className={primary} onClick={() => setDraft(blank)}><Plus className="size-4" aria-hidden />New article</button></>} />
    {error && <div role="alert" className={panel}><p>{error}</p><button type="button" className={`${secondary} mt-3`} onClick={() => void load()}>Try again</button></div>}
    {!data ? !error && <div aria-label="Loading" className="h-60 animate-pulse rounded-2xl bg-elevated" /> : <>
      <section className={panel} aria-labelledby="gaps"><h2 id="gaps" className="text-lg font-bold">Questions without an answer</h2><p className="mt-0.5 text-sm text-muted">What people searched the help for and didn’t find. Mint doesn’t keep who asked.</p>
        {data.gaps.length ? <ul className="mt-4 divide-y divide-line/50">{data.gaps.map(({ question, times }) => <li key={question} className="flex flex-wrap items-center gap-2 py-2"><span className="min-w-0 flex-1 truncate font-semibold">{question}</span><span className="text-sm text-muted tabular-nums">{times}×</span>
          {data.assistant ? <button type="button" className={secondary} disabled={!!busy} onClick={() => void write(question)}>{busy === question ? <Loader2 className="size-4 animate-spin" aria-hidden /> : <Sparkles className="size-4" aria-hidden />}Draft an answer</button>
            : <button type="button" className={secondary} onClick={() => setDraft({ ...blank, title: question, answers: question })}><Pencil className="size-4" aria-hidden />Answer</button>}
          <button type="button" aria-label={`Dismiss ${question}`} className="grid size-11 place-items-center rounded-full text-muted hover:bg-hover hover:text-fg" onClick={() => void drop(`gap?question=${encodeURIComponent(question)}`, "Dismissed")}><X className="size-4" aria-hidden /></button></li>)}</ul> : <p className="mt-4 text-sm text-muted">Nothing. Everybody found something.</p>}</section>
      <section className={panel} aria-labelledby="own"><h2 id="own" className="text-lg font-bold">Yours</h2>
        {data.own.length ? <ul className="mt-3 divide-y divide-line/50">{data.own.map((article) => <Article key={article.slug} article={article} tag={article.published ? "" : "Draft"} busy={busy === article.slug} edit={() => setDraft({ ...article, known: true })} />)}</ul> : <p className="mt-3 text-sm text-muted">No articles of your own yet.</p>}</section>
      <section className={panel} aria-labelledby="shipped"><h2 id="shipped" className="text-lg font-bold">From Mint</h2><p className="mt-0.5 text-sm text-muted">Changing one makes your own copy, which no longer follows updates.</p>
        <ul className="mt-3 divide-y divide-line/50">{data.shipped.map((article) => <Article key={article.slug} article={article} tag={article.admin ? "Administrators" : ""} busy={busy === article.slug} edit={() => void edit(article)} />)}</ul></section></>}
    {draft && <Writer key={draft.slug + draft.answers} draft={draft} close={() => setDraft(null)} saved={() => { setDraft(null); showToast("Article saved", "success"); void load(); }}
      remove={draft.known && data?.own.some(({ slug }) => slug === draft.slug) ? () => { setDraft(null); void drop(draft.slug, "Article deleted"); } : undefined} />}
  </section>;
}

function Article({ article, tag, busy, edit }: { article: { title: string; summary: string } & Votes; tag: string; busy: boolean; edit(): void }) {
  return <li className="flex items-center gap-3 py-2"><div className="min-w-0 flex-1"><p className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-0.5"><span className="min-w-0 break-words font-semibold">{article.title}</span>{tag && <span className="shrink-0 rounded-full bg-hover px-2 py-0.5 text-xs text-muted">{tag}</span>}</p><p className="truncate text-sm text-muted">{article.summary}</p></div>
    {article.up + article.down > 0 && <p className={`flex items-center gap-2 text-sm tabular-nums ${article.down > article.up ? "text-warn" : "text-muted"}`}><ThumbsUp className="size-4" aria-label="Helped" />{article.up}<ThumbsDown className="size-4" aria-label="Didn’t help" />{article.down}</p>}
    <button type="button" aria-label={`Edit ${article.title}`} disabled={busy} className="grid size-11 shrink-0 place-items-center rounded-full text-muted hover:bg-hover hover:text-fg" onClick={edit}>{busy ? <Loader2 className="size-4 animate-spin" aria-hidden /> : <Pencil className="size-4" aria-hidden />}</button></li>;
}

function Writer({ draft, close, saved, remove }: { draft: Draft; close(): void; saved(): void; remove?: () => void }) {
  const [now, setNow] = useState(draft), [look, setLook] = useState(false), [error, setError] = useState(""), [busy, setBusy] = useState(false);
  const set = (part: Partial<Draft>) => setNow((before) => ({ ...before, ...part }));
  const save = async (event: FormEvent) => {
    event.preventDefault(); setBusy(true); setError("");
    const { title, summary, topic, body, published, answers } = now;
    try { await mintRequest(`${at}/${now.known ? now.slug : slugOf(now.slug || title)}`, "PUT", { title, summary, topic, body, published, ...answers ? { answers } : {} }); saved(); }
    catch (failure) { setError(says(failure)); setBusy(false); }
  };
  return <Dialog open onOpenChange={(open) => { if (!open) close(); }} title={now.known ? "Edit article" : "New article"}>
    <form className="mt-2 space-y-4" onSubmit={(event) => void save(event)}>
      <Field label="Title"><input className={field} required maxLength={100} value={now.title} onChange={(event) => set({ title: event.target.value })} /></Field>
      <div className="grid gap-4 sm:grid-cols-2"><Field label="Topic"><input className={field} required maxLength={40} value={now.topic} onChange={(event) => set({ topic: event.target.value })} /></Field>
        <Field label="In one line"><input className={field} maxLength={200} value={now.summary} onChange={(event) => set({ summary: event.target.value })} /></Field></div>
      {look ? <div className="max-h-96 overflow-y-auto rounded-xl bg-bg/60 p-4"><RichText text={now.body} /></div>
        : <Field label="Text" hint="Markdown: ## for a heading, - for a list, [words](/support/name) for a link"><textarea className={`${field} font-mono text-sm`} required rows={12} maxLength={20000} value={now.body} onChange={(event) => set({ body: event.target.value })} /></Field>}
      {now.body.includes("[CHECK") && <p className="text-sm text-warn">The draft has a [CHECK] where it needs you.</p>}
      <Switch showLabel checked={now.published} onCheckedChange={(published) => set({ published })} label="Show it to everybody" />
      {error && <p role="alert" className="text-sm text-danger">{error}</p>}
      <div className="flex flex-wrap gap-2"><button className={`${primary} flex-1`} disabled={busy}>{busy && <Loader2 className="size-4 animate-spin" aria-hidden />}Save</button><button type="button" className={secondary} onClick={() => setLook(!look)}>{look ? "Write" : "Preview"}</button>
        {remove && <button type="button" className={`${secondary} text-danger`} onClick={remove}>Delete</button>}</div>
    </form></Dialog>;
}
