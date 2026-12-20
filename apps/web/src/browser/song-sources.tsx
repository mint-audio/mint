// Which source a song is taken from: a member's own choice, "Why this one?", and what the admin portal's page shares with them.
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { Check, Layers, Scale } from "lucide-react";
import { CHOOSING, choosingNow, choosingTitle, limitText, mySources, offerFrom, offerLabel, qualityLabel, SHARED_COPY, songChoice, sourceLine, type MySources, type MySourcesChange, type SongChoice, type SourceOffer } from "@mint/client/choosing";
import { landed } from "@mint/client/reorder";
import { useReorder } from "@/components/app/reorder";
import { useToast } from "@/components/ui/toast";
import { useAdminActions } from "@/lib/browser-actions";
import { mintRequest } from "./assistant";
import { navigate } from "./navigation";

export const says = (failure: unknown) => failure instanceof Error ? failure.message : "That didn’t work. Try again.";

/** Settings that show a change at once, save it, and go back if that fails. Null until they are there. */
export function useSaved<T, Change extends object>(path: string, read: (body: unknown) => T | null) {
  const [data, setData] = useState<T | null>(null), [error, setError] = useState("");
  const { showToast } = useToast();
  const kept = useRef<T | null>(null), saving = useRef(0), turn = useRef<Promise<unknown>>(Promise.resolve());
  const take = useCallback((body: unknown) => {
    const next = read(body);
    if (!next) throw new Error("This Mint server can’t choose between sources yet. Update it and try again.");
    kept.current = next;
    if (!saving.current) setData(next);
  }, [read]);
  const load = useCallback(() => mintRequest(path).then(take).then(() => setError(""), (failure: unknown) => setError(says(failure))), [path, take]);
  useEffect(() => { void load(); }, [load]);
  /** One change after the other, so the last one wins. */
  const change = (body: Change, shown: T) => {
    setData(shown); saving.current++;
    const work = turn.current.then(() => mintRequest(path, "PUT", body)).then((answer) => { saving.current--; take(answer); },
      (failure: unknown) => { if (!--saving.current) setData(kept.current); showToast(says(failure), "error"); });
    turn.current = work;
    return work;
  };
  return { data, error, load, change };
}

/** One of a few, each with a line about it. */
export function Options<T extends string>({ label, name, value, options, onChange, columns = false }: {
  label: string; name: string; value: T; options: readonly { id: T; title: string; detail: string }[]; onChange: (value: T) => void; /** Beside each other where there is room. */ columns?: boolean;
}) {
  return <div role="radiogroup" aria-label={label} className={columns ? `grid gap-2 ${options.length === 3 ? "sm:grid-cols-3" : "sm:grid-cols-2"}` : "-mx-2 space-y-1"}>
    {options.map(({ id, title, detail }) => <label key={id} className={`flex min-h-11 cursor-pointer items-start gap-3 rounded-xl px-3 has-focus-visible:outline-2 has-focus-visible:outline-action ${
      columns ? "py-3 ring-1 ring-line/60 hover:bg-hover/50 has-checked:bg-action/10 has-checked:ring-action" : "py-2 hover:bg-elevated/60"}`}>
      <input type="radio" name={name} value={id} checked={value === id} onChange={() => onChange(id)} className="mt-0.5 size-4.5 shrink-0 accent-action outline-none" />
      <span className="min-w-0"><span className="block text-sm font-semibold">{title}</span><span className="mt-0.5 block text-xs leading-relaxed text-muted">{detail}</span></span>
    </label>)}
  </div>;
}

/** Sources in the order they count. With `onOrder` they can be dragged, or moved with the arrow keys. */
export function SourceList<T extends { id: string; name: string }>({ label, sources, onOrder, line, end }: {
  label: string; sources: readonly T[]; onOrder?: (order: string[]) => void; line: (source: T) => ReactNode; end?: (source: T) => ReactNode;
}) {
  const keys = sources.map(({ id }) => id), byId = new Map(sources.map((source) => [source.id, source]));
  const { order, handle } = useReorder(keys, (key, landing) => onOrder?.(landed(keys, key, landing)));
  return <ol aria-label={label} className="divide-y divide-line/40">{order.map((id, index) => {
    const source = byId.get(id)!;
    return <li key={id} className="flex min-h-16 items-center gap-3 py-2">
      {onOrder && <span aria-hidden className="w-5 shrink-0 text-center text-sm font-bold tabular-nums text-muted">{index + 1}</span>}
      <div className="min-w-0 flex-1"><p className="truncate text-sm font-semibold">{source.name}</p><p className="text-xs leading-relaxed text-muted">{line(source)}</p></div>
      {end?.(source)}
      {onOrder && sources.length > 1 && handle(id, source.name)}
    </li>;
  })}</ol>;
}

const card = "rounded-xl border border-line/50 bg-bg/50 p-4 sm:p-5";

/** Settings → Where songs come from. */
export function MySourcesSettings({ mine, onChange }: { mine: MySources; onChange: (change: MySourcesChange, shown: MySources) => void }) {
  const { server, mayChoose, sources } = mine, now = choosingNow(mine), own = mayChoose ? mine.mode : null;
  const about = CHOOSING.find(({ id }) => id === now)!;
  return <div className="space-y-4">
    <div className={card}>
      {mayChoose ? <Options label="Where songs come from" name="my-choosing" value={own ?? "server"}
        options={[{ id: "server", title: "Like this server", detail: `${choosingTitle(server.mode)} for now` }, ...CHOOSING]}
        onChange={(picked) => { const mode = picked === "server" ? null : picked; onChange({ mode }, { ...mine, mode }); }} />
        : <p className="text-sm"><span className="font-semibold">{about.title}</span><span className="mt-0.5 block text-muted">{about.detail.replace(/\.$/, "")}. Whoever runs this server decides.</span></p>}
    </div>
    <section className={card} aria-labelledby="my-sources">
      <h3 id="my-sources" className="font-bold">{own === "order" ? "My order" : "Sources"}</h3>
      {own === "order" && <p className="mt-0.5 text-xs text-muted">Drag a source to move it. The first one that has a song is taken.</p>}
      <div className="mt-2"><SourceList label={own === "order" ? "My order" : "Sources"} sources={sources} line={sourceLine}
        onOrder={own === "order" ? (order) => onChange({ order }, { ...mine, order, sources: order.map((id) => sources.find((source) => source.id === id)!) }) : undefined} /></div>
    </section>
    <p className="max-w-prose text-sm text-muted">{[limitText(server.highest), SHARED_COPY].filter(Boolean).join(" ")}</p>
  </div>;
}

/** What each source said about one song. */
export function Offers({ offers }: { offers: readonly (SourceOffer & { more?: string | null })[] }) {
  return <ul className="divide-y divide-line/40">{offers.map((offer, index) => {
    const from = offerFrom(offer);
    return <li key={index} className="flex items-center gap-3 py-2.5 text-sm">
      <span className={`grid size-6 shrink-0 place-items-center rounded-full ${offer.taken ? "bg-action text-action-ink" : "bg-hover text-transparent"}`}>{offer.taken && <Check className="size-4" aria-label="Taken" />}</span>
      <div className="min-w-0 flex-1"><p className={`truncate ${offer.taken ? "font-bold" : "font-semibold"}`}>{offer.name}{from && <span className="font-normal text-muted"> · {from}</span>}</p>
        <p className="text-xs tabular-nums text-muted">{[offerLabel(offer), offer.more].filter(Boolean).join(" · ")}</p></div>
    </li>;
  })}</ul>;
}

export const QualityBadge = ({ quality }: { quality: SongChoice["quality"] }) => {
  const label = qualityLabel(quality);
  return label && <span className={`inline-flex items-center rounded-full px-3 py-1 text-xs font-bold ${quality?.lossless ? "bg-action/15 text-action" : "bg-elevated text-muted"}`}>{label}</span>;
};

const quiet = "-ml-3 mt-1 inline-flex min-h-11 items-center gap-2 rounded-full px-3 text-sm font-semibold text-muted hover:bg-elevated hover:text-fg focus-visible:outline-2 focus-visible:outline-mint";
export function WhyView({ choice, onCompare, onVersions }: { choice: SongChoice; onCompare?: () => void; /** Opens the song's Versions. */ onVersions?: () => void }) {
  return <section aria-labelledby="why-this-one" className="mb-6 rounded-xl bg-surface/60 p-4">
    <div className="flex flex-wrap items-center justify-between gap-2"><h3 id="why-this-one" className="font-bold">Why this one?</h3><QualityBadge quality={choice.quality} /></div>
    <p className="mt-1 text-sm text-muted">{choice.reason}</p>
    {choice.offers.length > 1 && <div className="mt-2"><Offers offers={choice.offers} /></div>}
    {(onVersions || onCompare && choice.offers.length > 1) && <div className="flex flex-wrap gap-x-4">
      {onVersions && <button type="button" onClick={onVersions} className={quiet}><Layers className="size-4" aria-hidden />Versions</button>}
      {onCompare && choice.offers.length > 1 && <button type="button" onClick={onCompare} className={quiet}><Scale className="size-4" aria-hidden />Compare sources</button>}</div>}
  </section>;
}

/** In a song's details. Nothing for songs from before Mint compared sources. */
export function WhyThisOne({ id, close, onVersions }: { id: string; close: () => void; onVersions?: () => void }) {
  const admin = useAdminActions(), { showToast } = useToast();
  const [choice, setChoice] = useState<SongChoice | null>(null);
  useEffect(() => {
    let active = true;
    void mintRequest(`/api/sources/songs/${encodeURIComponent(id)}`).then((body) => { if (active) setChoice(songChoice(body)); }, () => undefined);
    return () => { active = false; };
  }, [id]);
  if (!choice) return null;
  const compare = () => void mintRequest("/api/admin/sources/compare", "POST", { trackIds: [id] }).then(() => { close(); navigate("/app/manage?tab=sources#compare"); }, (failure: unknown) => showToast(says(failure), "error"));
  return <WhyView choice={choice} onCompare={admin ? compare : undefined} onVersions={onVersions} />;
}

/** Only where there is something to choose. */
export const useMySources = () => useSaved<MySources, MySourcesChange>("/api/sources", mySources);
