// Admin portal → Plugins → Sources → Linked music: which source describes the music of a source that has files, what Mint linked
// and why, and undoing or linking by hand.
import { useCallback, useEffect, useRef, useState } from "react";
import { ArrowRight, Link2, Loader2, Search } from "lucide-react";
import { formatDuration } from "@/lib/format";
import { albumPath, artistPath } from "@mint/client/links";
import { qualityLabel } from "@mint/client/choosing";
import {
  clueText, LINK_PAIRS_PATH, LINK_STATES, linkCandidates, linkCandidatesPath, linkStateText, pluginLink, pluginLinkPath, pluginLinksPage, pluginLinksPath,
  type LinkCandidates, type LinkClue, type LinkCounts, type LinkKind, type LinkSide, type LinksFilter, type LinkState, type PluginLink, type PluginLinksPage,
} from "@mint/client/plugin-links";
import { Artwork } from "@/components/artwork";
import { Dialog } from "@/components/ui/interactive";
import { useToast } from "@/components/ui/toast";
import { mintRequest } from "./assistant";
import Link from "./link";
import { says } from "./song-sources";
import { useSources } from "./sources";
import { field, focus, ghost, panel, primary, secondary } from "./stations-admin/shared";

const KINDS: { id: LinkKind | ""; title: string }[] = [{ id: "", title: "Everything" }, { id: "album", title: "Albums" }, { id: "song", title: "Songs" }, { id: "artist", title: "Artists" }];
/** "120 linked, 3 not sure, 12 found nothing, 40 still to look at". */
export const countsText = ({ auto, manual, unsure, none, waiting }: Omit<LinkCounts, "hidden">) => [
  auto + manual > 0 && `${(auto + manual).toLocaleString()} linked`, unsure > 0 && `${unsure.toLocaleString()} not sure`,
  none > 0 && `${none.toLocaleString()} found nothing`, waiting > 0 && `${waiting.toLocaleString()} still to look at`,
].filter((text) => typeof text === "string").join(", ") || "Nothing looked at yet";

/** What the "Described by" menu sends for "as Mint chooses": nothing chosen. */
const USUAL = "usual";
/** Who describes a source while nobody chose: Mint's catalog where its songs lack artists or covers, else nobody. */
export const usualText = (usual: { name: string } | null) => `Mint’s choice (${usual ? usual.name : "nobody"})`;
/** "3 links of sources that are gone or off aren’t shown." */
export const hiddenText = (hidden: number) => hidden === 1
  ? "1 link of a source that is gone or switched off isn’t shown. It counts again when the source is back."
  : `${hidden.toLocaleString()} links of sources that are gone or switched off aren’t shown. They count again when the source is back.`;

const pill = (on: boolean) => `min-h-11 shrink-0 rounded-full px-4 text-sm font-semibold ${focus} ${on ? "bg-elevated text-fg shadow" : "text-muted hover:text-fg"}`;
const select = `min-h-11 rounded-xl bg-elevated px-3 text-sm font-semibold ring-1 ring-line/60 ${focus}`;

/** Shown only once some source has files that another could describe. */
export function LinkedMusic() {
  const sources = useSources();
  const { showToast } = useToast();
  const [filter, setFilter] = useState<LinksFilter>({});
  const [page, setPage] = useState<PluginLinksPage | null>(null), [error, setError] = useState(""), [loading, setLoading] = useState(false);
  const [byHand, setByHand] = useState<PluginLink | null>(null);
  const asked = useRef(0);
  /** The first page for a filter, or the next one after `next`. */
  const load = useCallback(async (wanted: LinksFilter, more = false) => {
    const turn = ++asked.current;
    setLoading(true);
    try {
      const next = pluginLinksPage(await mintRequest(pluginLinksPath(wanted)));
      if (turn !== asked.current) return;
      if (!next) throw new Error("This Mint server can’t link music yet. Update it and try again.");
      setPage((old) => more && old ? { ...next, links: [...old.links, ...next.links.filter(({ id }) => !old.links.some((known) => known.id === id))] } : next);
      setError("");
    } catch (failure) { if (turn === asked.current) setError(says(failure)); } finally { if (turn === asked.current) setLoading(false); }
  }, []);
  // A search waits for the typing to end.
  useEffect(() => { const timer = window.setTimeout(() => void load(filter), filter.q ? 350 : 0); return () => window.clearTimeout(timer); }, [filter, load]);
  const change = (next: Partial<LinksFilter>) => setFilter((old) => ({ ...old, ...next, next: undefined }));
  /** A link as the server has it now; the counts are asked for again. */
  const changed = (link: PluginLink | null, id: string) => {
    if (link) setPage((old) => old && { ...old, links: old.links.map((known) => known.id === id ? link : known) });
    void mintRequest(pluginLinksPath({ ...filter, next: undefined })).then((body) => {
      const fresh = pluginLinksPage(body);
      if (fresh) setPage((old) => old && { ...old, counts: fresh.counts, pairs: fresh.pairs });
    }, () => undefined);
  };
  const act = async (link: PluginLink, method: "POST" | "DELETE", described?: string) => {
    try {
      const body = await mintRequest(method === "DELETE" ? pluginLinkPath(link.id) : pluginLinksPath(), method,
        method === "POST" ? { item: link.item.id, described: described ?? link.described?.id } : undefined);
      changed(pluginLink(body) ?? (method === "DELETE" ? { ...link, state: "none", described: null, refused: link.refused + 1 } : null), link.id);
      showToast(method === "DELETE" ? `Unlinked. Mint won’t link ${link.item.title} to that again by itself.` : `Linked ${link.item.title}`, method === "DELETE" ? "neutral" : "success");
      return true;
    } catch (failure) { showToast(says(failure), "error"); return false; }
  };
  const describe = async (supplier: string, describedBy: string | null) => {
    try { await mintRequest(LINK_PAIRS_PATH, "PUT", { supplier, describedBy }); await load(filter); } catch (failure) { showToast(says(failure), "error"); }
  };

  if (!page) return error ? <section className={panel}><h2 className="text-lg font-bold">Linked music</h2>
    <p role="alert" className="mt-3 flex flex-wrap items-center gap-3 text-sm text-danger">{error}<button type="button" className={secondary} onClick={() => void load(filter)}>Try again</button></p></section>
    : loading ? <div aria-label="Loading" className="h-40 animate-pulse rounded-2xl bg-elevated" /> : null;
  if (!page.pairs.length) return null;
  const state = filter.state ?? "", total = (counts: LinkCounts) => counts.auto + counts.manual + counts.unsure + counts.none;
  return <section className={panel} aria-labelledby="linked-music">
    <h2 id="linked-music" className="flex items-center gap-2 text-lg font-bold"><Link2 className="size-5 text-muted" aria-hidden />Linked music</h2>
    <p className="mt-1 max-w-prose text-sm text-muted">Songs and albums of a source with files are linked to the same ones of a source that describes music, so they get its artist, cover, lyrics and radio. Mint links only what it is sure of, slowly and in the background.</p>

    <ul aria-label="Who describes whom" className="mt-4 divide-y divide-line/40 border-y border-line/40">{page.pairs.map(({ supplier, describedBy, describer, usual, counts }) =>
      <li key={supplier.source} className="flex flex-wrap items-center justify-between gap-x-4 gap-y-2 py-3">
        <div className="min-w-0"><p className="font-semibold">{supplier.name}</p><p className="text-xs text-muted">{describer ? countsText(counts) : "Its music stays as its files say"}</p></div>
        <label className="flex w-full items-center gap-2 text-sm text-muted sm:w-auto"><span className="shrink-0">Described by</span>
          <select className={`${select} min-w-0 flex-1 sm:flex-none`} value={describedBy ?? USUAL} onChange={(event) => void describe(supplier.source, event.target.value === USUAL ? null : event.target.value)}>
            <option value={USUAL}>{usualText(usual ?? (describedBy === null ? describer : null))}</option>
            {page.describers.filter(({ source }) => source !== supplier.source).map(({ source, name }) =>
              <option key={source} value={source}>{name === sources.catalog ? `Mint’s catalog (${name})` : name}</option>)}
            <option value="">Nobody</option>
          </select></label>
      </li>)}</ul>

    <div className="mt-5 flex flex-wrap items-center gap-2">
      <div role="group" aria-label="Show" className="flex max-w-full flex-wrap rounded-3xl bg-bg/60 p-1 ring-1 ring-line/50">
        {[{ id: "" as const, title: "All", count: total(page.counts) }, ...[LINK_STATES[2], LINK_STATES[0], LINK_STATES[1], LINK_STATES[3]].map(({ id, title }) => ({ id, title, count: page.counts[id] }))].map(({ id, title, count }) =>
          <button key={id} type="button" aria-pressed={state === id} className={pill(state === id)} onClick={() => change({ state: (id || undefined) as LinkState | undefined })}>
            {title}{count > 0 && <span className="ml-1.5 tabular-nums text-muted">{count.toLocaleString()}</span>}</button>)}
      </div>
      <select aria-label="Kind" className={select} value={filter.kind ?? ""} onChange={(event) => change({ kind: (event.target.value || undefined) as LinkKind | undefined })}>
        {KINDS.map(({ id, title }) => <option key={id} value={id}>{title}</option>)}</select>
      {page.pairs.length > 1 && <select aria-label="Source" className={select} value={filter.supplier ?? ""} onChange={(event) => change({ supplier: event.target.value || undefined })}>
        <option value="">Every source</option>{page.pairs.map(({ supplier }) => <option key={supplier.source} value={supplier.source}>{supplier.name}</option>)}</select>}
      <label className="relative min-w-48 flex-1"><span className="sr-only">Search links</span>
        <Search className="pointer-events-none absolute left-3.5 top-1/2 size-4 -translate-y-1/2 text-muted" aria-hidden />
        <input type="search" value={filter.q ?? ""} placeholder="Title or artist" onChange={(event) => change({ q: event.target.value || undefined })} className={`${field} min-h-11 py-2 pl-10`} /></label>
    </div>

    {page.counts.hidden > 0 && <p className="mt-3 text-sm text-muted">{hiddenText(page.counts.hidden)}</p>}
    {error && <p role="alert" className="mt-4 flex flex-wrap items-center gap-3 text-sm text-danger">{error}<button type="button" className={secondary} onClick={() => void load(filter)}>Try again</button></p>}
    {page.links.length ? <ul aria-label="Links" className={`mt-3 divide-y divide-line/40 transition-opacity ${loading && !filter.next ? "opacity-60" : ""}`}>
      {page.links.map((link) => <LinkRow key={link.id} link={link} onUndo={() => void act(link, "DELETE")} onTake={() => void act(link, "POST")} onByHand={() => setByHand(link)} />)}
    </ul> : !loading && <p className="mt-6 text-sm text-muted">{filter.q ? `Nothing matches “${filter.q}”.` : state === "unsure" ? "Nothing to look at: Mint was sure of everything so far." : "Nothing here yet. This fills up as Mint looks at the music."}</p>}
    {page.next && <div className="mt-4 flex justify-center"><button type="button" className={secondary} disabled={loading} onClick={() => { const next = { ...filter, next: page.next! }; void load(next, true); }}>
      {loading && <Loader2 className="size-4 animate-spin" aria-hidden />}Show more</button></div>}
    {byHand && <ByHand link={byHand} close={() => setByHand(null)} onLink={(described) => act(byHand, "POST", described)} />}
  </section>;
}

function Side({ side, kind, from, open = false }: { side: LinkSide; kind: LinkKind; from: string; open?: boolean }) {
  const more = [kind === "album" ? side.artist : [side.artist, side.album].filter(Boolean).join(" · "), kind === "album" ? side.year : side.seconds ? formatDuration(side.seconds) : null,
    qualityLabel(side.quality)].filter(Boolean).join(" · ");
  const href = open ? kind === "album" ? albumPath(side.id) : kind === "artist" ? artistPath(side.id) : null : null;
  return <div className="flex min-w-0 items-center gap-3">
    <Artwork track={{ artworkUrl: side.picture ?? "" }} className={`size-12 shrink-0 ${kind === "artist" ? "rounded-full!" : "rounded"}`} />
    <div className="min-w-0">
      <p className="text-[11px] font-bold uppercase tracking-wide text-muted">{from}</p>
      {href ? <Link href={href} className="block truncate font-semibold hover:underline">{side.title}</Link> : <p className="truncate font-semibold">{side.title}</p>}
      {(more || side.explicit) && <p className="truncate text-sm text-muted">{side.explicit && "Explicit · "}{more}</p>}
    </div>
  </div>;
}

function Clues({ clues, names, note }: { clues: LinkClue[]; names: { supplier: string; describer: string }; note?: string | false }) {
  return <ul className="mt-2 space-y-1 text-sm text-muted">{clues.map((clue, index) =>
    <li key={index} className={`flex gap-2 ${clue.clue === "doubt" ? "text-warn" : ""}`}><span aria-hidden>{clue.clue === "doubt" ? "!" : "·"}</span>{clueText(clue, names)}</li>)}
    {note && <li className="flex gap-2"><span aria-hidden>·</span>{note}</li>}</ul>;
}

export function LinkRow({ link, onUndo, onTake, onByHand }: { link: PluginLink; onUndo: () => void; onTake: () => void; onByHand: () => void }) {
  const names = { supplier: link.supplier.name, describer: link.describer.name };
  const linked = link.state === "auto" || link.state === "manual";
  const notes = [link.madeBy && `Linked by ${link.madeBy}.`,
    link.refused > 0 && `Undone ${link.refused === 1 ? "once" : `${link.refused} times`} before; Mint doesn’t link to that again by itself.`].filter((note) => typeof note === "string");
  const clean = link.single && "Members who hear only clean songs get this file only where the song has no other version.";
  return <li className="py-4">
    <div className="grid items-center gap-x-4 gap-y-2 sm:grid-cols-[minmax(0,1fr)_auto_minmax(0,1fr)]">
      <Side side={link.item} kind={link.kind} from={link.supplier.name} />
      <ArrowRight className="hidden size-5 text-muted sm:block" aria-label="is linked to" />
      {link.described ? <div className="border-l-2 border-line/50 pl-3 sm:border-0 sm:pl-0"><Side side={link.described} kind={link.kind} from={link.describer.name} open /></div>
        : <p className="text-sm text-muted sm:pl-0">Not linked to anything in {link.describer.name}</p>}
    </div>
    <div className="mt-2 flex flex-wrap items-center justify-between gap-2">
      <p className="text-xs font-semibold text-muted">{linkStateText(link)} · {link.kind === "album" ? "Album" : link.kind === "artist" ? "Artist" : "Song"}</p>
      <div className="flex flex-wrap gap-2">
        {link.state === "unsure" && link.described && <button type="button" className={primary} onClick={onTake}>Take</button>}
        {linked && <button type="button" className={secondary} onClick={onUndo}>Undo</button>}
        <button type="button" className={ghost} onClick={onByHand}>Link by hand</button>
      </div>
    </div>
    {(link.evidence.length > 0 || clean) && (link.state === "unsure" ? <Clues clues={link.evidence} names={names} note={clean} />
      : <details className="mt-1"><summary className={`inline-flex min-h-11 w-fit cursor-pointer items-center rounded text-sm text-muted ${focus}`}>Why?</summary><Clues clues={link.evidence} names={names} note={clean} /></details>)}
    {notes.map((note) => <p key={note} className="mt-1 text-xs text-muted">{note}</p>)}
  </li>;
}

/** Searches the describer, and links to what the administrator picks. */
function ByHand({ link, close, onLink }: { link: PluginLink; close: () => void; onLink: (described: string) => Promise<boolean> }) {
  const [query, setQuery] = useState(""), [found, setFound] = useState<LinkCandidates | null>(null), [error, setError] = useState(""), [busy, setBusy] = useState("");
  const names = { supplier: link.supplier.name, describer: link.describer.name };
  useEffect(() => {
    let active = true;
    setFound(null);
    const timer = window.setTimeout(() => void mintRequest(linkCandidatesPath(link.item.id, query.trim() || undefined)).then((body) => {
      const next = linkCandidates(body);
      if (active) { setFound(next ?? { candidates: [] }); setError(next ? "" : "The answer couldn’t be read. Try again."); }
    }, (failure: unknown) => { if (active) setError(says(failure)); }), query ? 400 : 0);
    return () => { active = false; window.clearTimeout(timer); };
  }, [link.item.id, query]);
  const pick = async (id: string) => { setBusy(id); if (await onLink(id)) close(); else setBusy(""); };
  return <Dialog open onOpenChange={(open) => { if (!open) close(); }} title="Link by hand" className="w-[min(calc(100%-2rem),40rem)]">
    <Side side={link.item} kind={link.kind} from={link.supplier.name} />
    <label className="relative mt-4 block"><span className="sr-only">Search {link.describer.name}</span>
      <Search className="pointer-events-none absolute left-3.5 top-1/2 size-4 -translate-y-1/2 text-muted" aria-hidden />
      <input type="search" autoFocus value={query} placeholder={`Search ${link.describer.name}`} onChange={(event) => setQuery(event.target.value)} className={`${field} min-h-11 py-2 pl-10`} /></label>
    {error && <p role="alert" className="mt-3 text-sm text-danger">{error}</p>}
    {!found ? !error && <div aria-label="Loading" className="mt-4 h-32 animate-pulse rounded-xl bg-elevated" />
      : found.candidates.length ? <ul aria-label="Found" className="mt-3 max-h-[min(60dvh,32rem)] divide-y divide-line/40 overflow-y-auto">{found.candidates.map(({ described, confidence, evidence }) =>
        <li key={described.id} className="py-3">
          <div className="flex items-center gap-3"><div className="min-w-0 flex-1"><Side side={described} kind={link.kind} from={confidence === "sure" ? "Fits surely" : confidence === "likely" ? "Fits" : confidence === "unsure" ? "Might fit" : "Mint can’t tell"} /></div>
            <button type="button" className={secondary} disabled={!!busy} onClick={() => void pick(described.id)}>
              {busy === described.id && <Loader2 className="size-4 animate-spin" aria-hidden />}Link</button></div>
          {evidence.length > 0 && <Clues clues={evidence} names={names} />}
        </li>)}</ul>
      : <p className="mt-4 text-sm text-muted">{link.describer.name} found nothing{query.trim() ? ` for “${query.trim()}”` : ""}. Try other words.</p>}
  </Dialog>;
}
