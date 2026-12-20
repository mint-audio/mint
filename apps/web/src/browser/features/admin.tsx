import { AlertTriangle, Check } from "lucide-react";
import { useEffect, useState } from "react";
import { FEATURE_GONE, featurePackPath, featureRunPath, featureServerPath, readFeatureServer, type Feature, type FeaturePack, type FeatureServer } from "@mint/client/features";
import { Dialog } from "@/components/ui/interactive";
import { Button } from "@/components/ui/primitives";
import { useToast } from "@/components/ui/toast";
import Link from "../link";
import { useSearchParams } from "../navigation";
import { ago } from "../server-health";
import { AdminHeader, secondary } from "../stations-admin/shared";
import { AppPage } from "./app-page";
import { featureRequest, useFeature, useVoice } from "./api";
import { FeatureGlyph } from "./icons";
import { useFeatureData } from "./load";
import { FeatureScreen } from "./page";
import { SavedFields } from "./settings";
import { pageHref } from "./surface";

/** What it adds to Mint, in the words of the app. */
export const featureBrings = ({ pages, home, panel, artist, companion, actions, notices }: Feature, voice = false): string[] => [
  voice && "A button under the lyrics", pages.some(({ menu, admin }) => menu && !admin) && "Pages of its own", home && "A card on Home", panel && "Beside the player", artist && "On artist pages", companion && "A companion", actions.length > 0 && "In song menus", notices && "Messages",
].filter((text) => typeof text === "string");

const heading = "text-base font-bold";
const when = (at: string) => new Date(at).toLocaleString(undefined, { weekday: "short", hour: "numeric", minute: "2-digit" });

/** The files that the chosen way needs, and those of another way until Mint starts again. */
export function FeaturePacks({ packs, busy, fetch, stop }: { packs: FeaturePack[]; busy: boolean; fetch: (pack: FeaturePack) => void; stop: (pack: FeaturePack) => void }) {
  const shown = packs.filter(({ chosen, state }) => chosen || state === "ready" || state === "fetching");
  if (!shown.length) return null;
  return <section><h3 className={heading}>Files it needs</h3><ul className="mt-2 divide-y divide-line/50">{shown.map((pack) => {
    const { id, name, about, chosen, size, state, note } = pack, done = Math.floor(pack.done * 100), bad = state === "failed" || state === "unfit";
    return <li key={id} className="py-3 text-sm"><div className="flex items-center gap-3"><span className="min-w-0 flex-1"><span className="block font-semibold">{name}<span className="font-normal text-muted">{size && `, ${size}`}</span></span>
      {about && <span className="block text-muted">{about}</span>}{note && <span className={`block ${bad ? "text-warn" : "text-muted"}`}>{note}</span>}
      {state === "ready" && <span className="flex items-center gap-1.5 text-muted"><Check className="size-3.5 shrink-0 text-success" aria-hidden />{chosen ? "Here" : "Not used any more. Goes away when Mint starts again"}</span>}</span>
      {state === "fetching" ? <Button variant="secondary" className="rounded-full" disabled={busy} aria-label={`Stop fetching ${name}`} onClick={() => stop(pack)}>Stop</Button>
        : state !== "ready" && state !== "unfit" && <Button variant="primary" className="rounded-full" disabled={busy} aria-label={`${state === "failed" ? "Try again to fetch" : "Fetch"} ${name}`} onClick={() => fetch(pack)}>{state === "failed" ? "Try again" : "Download"}</Button>}</div>
      {state === "fetching" && <div className="mt-2 flex items-center gap-3"><div role="progressbar" aria-label={`Fetching ${name}`} aria-valuemin={0} aria-valuemax={100} aria-valuenow={done} className="h-2 min-w-0 flex-1 overflow-hidden rounded-full bg-hover"><i className="block h-full rounded-full bg-mint transition-[width] duration-500" style={{ width: `${done}%` }} /></div><span className="tabular-nums text-muted">{done}%</span></div>}
    </li>;
  })}</ul></section>;
}

/** An administrator's settings of a feature: its fields, what runs, and what is planned. */
export function FeatureServerDialog({ feature, close }: { feature: Feature; close: () => void }) {
  const at = featureServerPath(feature.id), { showToast } = useToast(), [running, setRunning] = useState("");
  const { data, error, reload, set } = useFeatureData<FeatureServer>({ path: at, key: `server:${feature.id}`, id: feature.id, place: "server", read: readFeatureServer });
  const run = async (tick: { id: string; name: string }) => {
    setRunning(tick.id);
    try { await featureRequest(featureRunPath(feature.id, tick.id), "POST", {}); showToast(`${tick.name}: done`, "success"); reload(); } catch (failure) { showToast(failure instanceof Error ? failure.message : "That didn’t work. Try again.", "error"); } finally { setRunning(""); }
  };
  const [asking, setAsking] = useState(false), coming = data?.packs.some(({ state }) => state === "fetching") ?? false;
  // Coming files are looked at often; nothing else here changes by itself.
  useEffect(() => {
    if (!coming) return;
    const timer = setInterval(reload, 1500);
    return () => clearInterval(timer);
  }, [coming, reload]);
  const pack = async ({ id }: FeaturePack, method: "POST" | "DELETE") => {
    setAsking(true);
    try { set(readFeatureServer(await featureRequest(featurePackPath(feature.id, id), method, method === "POST" ? {} : undefined))); } catch (failure) { showToast(failure instanceof Error ? failure.message : "That didn’t work. Try again.", "error"); } finally { setAsking(false); }
  };
  return <Dialog open onOpenChange={(open) => { if (!open) close(); }} title={`${feature.name} settings`}>
    {!data ? <p role="status" className="py-8 text-center text-sm text-muted">{error ? <>{error.message} <button type="button" onClick={reload} className="min-h-11 font-semibold text-fg hover:underline">Try again</button></> : "Loading…"}</p> : <div className="feature-dialog mt-4 space-y-7">
      {data.trouble && <p role="status" className="flex items-start gap-2 text-sm text-warn"><AlertTriangle className="mt-0.5 size-4 shrink-0" aria-hidden /><span>{data.trouble}{data.troubleAt ? ` (${ago(Date.parse(data.troubleAt))})` : ""}</span></p>}
      {data.fields.length > 0 && <SavedFields fields={data.fields} save={async (values) => set(readFeatureServer(await featureRequest(at, "PUT", { values })))} />}
      {data.needs.length > 0 && <p role="status" className="flex items-start gap-2 text-sm text-warn"><AlertTriangle className="mt-0.5 size-4 shrink-0" aria-hidden /><span>It also needs the {data.needs.length === 1 ? "plugin" : "plugins"} {data.needs.join(" and ")}, which {data.needs.length === 1 ? "isn’t" : "aren’t"} running here.</span></p>}
      <FeaturePacks packs={data.packs} busy={asking} fetch={(one) => void pack(one, "POST")} stop={(one) => void pack(one, "DELETE")} />
      {data.services.length > 0 && <section><h3 className={heading}>What runs</h3><ul className="mt-2 divide-y divide-line/50">{data.services.map((service) => <li key={service.id} className="flex items-start gap-3 py-3 text-sm">{service.ok ? <Check className="mt-0.5 size-4 shrink-0 text-success" aria-hidden /> : <AlertTriangle className="mt-0.5 size-4 shrink-0 text-warn" aria-hidden />}
        <span className="min-w-0 flex-1"><span className="block font-semibold">{service.name}</span>{service.about && <span className="block text-muted">{service.about}</span>}</span><span className={service.ok ? "text-muted" : "text-warn"}>{service.state}</span></li>)}</ul></section>}
      {data.schedule.length > 0 && <section><h3 className={heading}>What is planned</h3><ul className="mt-2 divide-y divide-line/50">{data.schedule.map((tick) => <li key={tick.id} className="flex items-center gap-3 py-3 text-sm"><span className="min-w-0 flex-1"><span className="block font-semibold">{tick.name}</span>
        <span className="block text-muted">{[tick.next && `Next ${when(tick.next)}`, tick.last ? `last ${ago(Date.parse(tick.last))}` : "not run yet"].filter(Boolean).join(" · ")}</span>{tick.trouble && <span className="block text-warn">{tick.trouble}</span>}</span><Button variant="secondary" className="rounded-full" loading={running === tick.id} aria-label={`Run now: ${tick.name}`} onClick={() => void run(tick)}>Run now</Button></li>)}</ul></section>}
      {data.asks.length > 0 && <section className="text-sm"><h3 className={heading}>What it may do</h3><ul className="mt-2 space-y-1 text-muted">{data.asks.map((line) => <li key={line}>{line}</li>)}</ul></section>}
      {data.waiting > 0 && <p className="text-sm text-muted">{data.waiting.toLocaleString()} {data.waiting === 1 ? "event waits" : "events wait"} for it.</p>}
    </div>}</Dialog>;
}

/** What a plugin that is a feature has on its card in the admin portal. Nothing while it is off. */
export function FeatureAdminLine({ id }: { id: string }) {
  const feature = useFeature(id), voice = useVoice(), [open, setOpen] = useState(false);
  if (!feature) return null;
  const first = feature.pages.find(({ admin }) => admin) ?? feature.pages.find(({ menu }) => menu);
  return <div className="mt-3"><ul aria-label="Adds" className="flex flex-wrap gap-2">{featureBrings(feature, voice?.feature === id).map((text) => <li key={text} className="flex items-center gap-1.5 rounded-full bg-hover px-3 py-1 text-xs font-semibold"><Check className="size-3.5 text-mint" aria-hidden />{text}</li>)}</ul>
    <div className="mt-4 flex flex-wrap gap-2">{first && <Link href={pageHref(feature, first.id)} className={secondary}>Open</Link>}<button type="button" className={secondary} onClick={() => setOpen(true)}>Settings</button></div>
    {open && <FeatureServerDialog feature={feature} close={() => setOpen(false)} />}</div>;
}

/** `/app/manage?tab=plugin:<id>[&page=][&item=]`: a feature's own pages for administrators, also while their own is off. */
export function FeatureAdminPage({ id }: { id: string }) {
  const params = useSearchParams(), feature = useFeature(id), [open, setOpen] = useState(false), pages = feature?.pages.filter(({ admin }) => admin) ?? [], page = pages.find((one) => one.id === params.get("page")) ?? pages[0], item = params.get("item") ?? undefined;
  if (!feature || !page) return <p role="status" className="text-muted">{feature && !page ? `${feature.name} has nothing to look after here.` : FEATURE_GONE} <Link href="/app/manage?tab=plugins" className="underline">All plugins</Link></p>;
  // It draws all of it itself, with its settings. What Mint asks of every plugin is under Plugins.
  if (page.app) return <AppPage feature={feature} place={{ page: page.id, ...(item ? { item } : {}) }} />;
  return <section className="mx-auto max-w-5xl space-y-6 pb-10">
    <AdminHeader icon={({ className }) => <FeatureGlyph icon={feature.icon} className={className} />} title={page.name} description={`Part of ${feature.name}. Only administrators see this.`} actions={<button type="button" className={secondary} onClick={() => setOpen(true)}>Settings</button>} />
    {pages.length > 1 && <nav aria-label={feature.name} className="flex flex-wrap gap-2">{pages.map((one) => <Link key={one.id} href={pageHref(feature, one.id)} aria-current={one === page ? "page" : undefined} className={`${secondary} ${one === page ? "ring-2 ring-mint" : ""}`}>{one.name}</Link>)}</nav>}
    <FeatureScreen key={`${page.id}/${item ?? ""}`} feature={feature} page={page.id} item={item} calm headed />
    {open && <FeatureServerDialog feature={feature} close={() => setOpen(false)} />}
  </section>;
}
