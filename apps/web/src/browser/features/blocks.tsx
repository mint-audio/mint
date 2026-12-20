import clsx from "clsx";
import { ChevronRight, Loader2 } from "lucide-react";
import { useEffect, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { liveValue, type Act, type Block, type FeatureButton, type FeatureCardInfo, type FeatureRowInfo, type Tone } from "@mint/client/feature-ui";
import { useActionMenu } from "@/components/app/action-menu";
import { FeatureCard } from "@/components/app/feature-card";
import { CollectionHeader } from "@/components/app/music-track-list";
import { useLivePlayer } from "@/components/app/player";
import { PlayFab, Shelf, TileArt } from "@/components/app/shelf";
import { Switch } from "@/components/ui/interactive";
import { Badge, Button } from "@/components/ui/primitives";
import Link from "../link";
import { RichText } from "../rich-text";
import { CompanionBlock } from "./companion";
import { FeatureForm } from "./form";
import { FeatureGlyph } from "./icons";
import { FeaturePicture, FeatureSleeve } from "./picture";
import { FeatureSongs } from "./songs";
import { pageHref, tapHref, usePress, useSurface } from "./surface";

const TONES: Record<Tone, string> = { plain: "text-fg", accent: "text-mint", good: "text-success", warn: "text-warn", danger: "text-danger" };
const ICON_TONES: Record<Tone, string> = { ...TONES, plain: "text-muted" };
const focus = "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-mint";
export const featureCardClass = "ui-card overflow-hidden rounded-xl border border-line/50 bg-bg/50";
type At = { /** Which block this is, so that each button knows itself. */ at: string };

export function ButtonView({ button: { label, icon, tone, tap }, at, quiet }: { button: FeatureButton; quiet?: boolean } & At) {
  const { busy, press } = usePress(at, tap);
  if (quiet) return <button type="button" onClick={press} disabled={busy} aria-busy={busy || undefined} className={`inline-flex min-h-11 shrink-0 items-center gap-2 rounded-full px-2 text-sm font-semibold text-muted hover:text-fg hover:underline ${focus}`}>{label}</button>;
  return <Button variant={tone === "main" ? "primary" : tone === "danger" ? "danger" : "secondary"} loading={busy} onClick={press} className="rounded-full px-5!">
    {busy ? <Loader2 className="size-4 animate-spin motion-reduce:animate-none" aria-hidden /> : icon && <FeatureGlyph icon={icon} className="size-4" />}{label}</Button>;
}
const Buttons = ({ buttons, at }: { buttons: FeatureButton[] } & At) => buttons.length > 0 && <div className="flex flex-wrap items-center gap-2">{buttons.map((button, index) => <ButtonView key={index} button={button} at={`${at}:b${index}`} />)}</div>;

/** The heading of a part of a page, as on Home. */
function PartHeading({ title, text, button, at, small }: { title?: string; text?: string; button?: FeatureButton; small?: boolean } & At) {
  if (!title) return null;
  return <div className="mb-2 flex items-end justify-between gap-3"><div className="min-w-0">
    {text && <p className="text-xs font-semibold text-muted">{text}</p>}
    <h2 className={clsx("break-words font-bold", small ? "text-lg" : "text-xl sm:text-2xl")}>{title}</h2></div>
    {button && <ButtonView button={button} at={`${at}:more`} quiet />}</div>;
}

/** A link where it leads to a page, else a button, else only words. */
function Press({ tap, at, label, className, children }: { tap: FeatureCardInfo["tap"]; label: string; className?: string; children?: ReactNode } & At) {
  const { feature } = useSurface(), { busy, press } = usePress(at, tap), href = tapHref(tap, feature);
  if (href) return <Link href={href} aria-label={children ? undefined : label} className={className}>{children}</Link>;
  return tap ? <button type="button" aria-label={children ? undefined : label} aria-busy={busy || undefined} disabled={busy} onClick={press} className={className}>{children}</button> : <span className={className}>{children}</span>;
}

/** A card like those of albums; what has no picture shows its icon. */
function Cover({ card, at }: { card: FeatureCardInfo } & At) {
  const { feature } = useSurface(), play = usePress(`${at}:play`, card.play && { do: "play", songs: card.play, at: 0 });
  return <li className="media-tile group relative min-w-0 rounded-lg p-2 transition-colors hover:bg-hover focus-within:bg-hover motion-reduce:transition-none">
    <div className="media-art relative">
      {card.picture ? <TileArt imageUrl={card.picture} round={card.round} className="w-full rounded-lg shadow-floating" /> : <FeatureSleeve icon={card.icon ?? feature.icon} colors={card.colors ?? feature.colors} className={clsx("w-full shadow-floating", card.round ? "rounded-full" : "rounded-lg")} />}
      {card.badge && <Badge className="feature-badge absolute left-2 top-2 whitespace-nowrap bg-bg/80! text-fg!">{card.badge}</Badge>}
      {card.play && <PlayFab label={card.title} pending={play.busy} onPlay={play.press} className="absolute bottom-2 right-2 z-10" />}
    </div>
    <Press tap={card.tap} at={at} label={card.title} className="media-title mt-2 block w-full truncate rounded text-left text-sm font-semibold focus-visible:outline-2 focus-visible:outline-mint">{card.tap && <span className="absolute inset-0" aria-hidden="true" />}{card.title}</Press>
    <p className="media-sub mt-0.5 truncate text-xs text-muted">{card.text || "\u00a0"}</p>
  </li>;
}

/** One of the large cards that lead Home. */
export function LeadCard({ card, at }: { card: FeatureCardInfo } & At) {
  const { feature } = useSurface(), open = usePress(at, card.tap), play = usePress(`${at}:play`, card.play && { do: "play", songs: card.play, at: 0 }), href = tapHref(card.tap, feature);
  return <FeatureCard kicker={card.kicker ?? feature.name} title={card.title} text={card.text ?? "\u00a0"} colors={card.colors ?? feature.colors} href={href} onOpen={!href && card.tap ? open.press : undefined}
    art={card.picture ? <TileArt imageUrl={card.picture} round={card.round} eager className={clsx("size-full", !card.round && "rounded-xl")} /> : <FeatureGlyph icon={card.icon ?? feature.icon} className="size-full" />}
    play={card.play && { onPlay: play.press, pending: play.busy, disabled: play.busy }} />;
}

function RowSwitch({ row, at }: { row: FeatureRowInfo } & At) {
  const { run } = useSurface(), { on, ...act } = row.switch! as { on: boolean } & Act;
  const [moved, setMoved] = useState<{ from: boolean; to: boolean } | null>(null), [error, setError] = useState("");
  const key = `${at}:switch`, busy = useSyncExternalStore(run.subscribe, () => run.busy(key), () => false);
  // It moves at once; the plugin's next answer says where it really is.
  const shown = moved && moved.from === on ? moved.to : on;
  const flip = async (to: boolean) => {
    setMoved({ from: on, to }); setError("");
    const sent = await run.send(key, act, { on: to });
    if (sent && !sent.ok) { setMoved(null); setError(sent.error); }
  };
  return <><Switch label={row.title} checked={shown} disabled={busy} onCheckedChange={(to) => void flip(to)} />{error && <p role="alert" className="basis-full pb-1 text-right text-sm text-danger">{error}</p>}</>;
}

function RowView({ row, at }: { row: FeatureRowInfo } & At) {
  const { run } = useSurface();
  const menu = useActionMenu(row.title, (row.menu ?? []).map(({ label, tone, tap }, index) => ({ label, danger: tone === "danger", onSelect: () => void run.press(`${at}:m${index}`, tap) })));
  const inner = <>
    {row.picture ? <TileArt imageUrl={row.picture} className="size-11 rounded-md" /> : row.icon && <FeatureGlyph icon={row.icon} className={clsx("size-5 shrink-0", ICON_TONES[row.tone])} />}
    <span className="min-w-0 flex-1"><span className={clsx("block break-words text-sm font-semibold", TONES[row.tone])}>{row.title}</span>{row.text && <span className="mt-0.5 block text-sm font-normal text-muted">{row.text}</span>}</span>
    {row.badge && <Badge>{row.badge}</Badge>}{row.value && <span className="shrink-0 text-sm tabular-nums text-muted">{row.value}</span>}
    {row.tap && !row.switch && <ChevronRight className="size-5 shrink-0 text-muted" aria-hidden />}
  </>;
  const line = "flex min-h-14 min-w-0 flex-1 items-center gap-3 px-4 py-3 text-left sm:px-5";
  return <li {...(row.menu ? menu.targetProps : {})} className="group flex flex-wrap items-center pr-2 last:pr-2">
    <Press tap={row.tap} at={at} label={row.title} className={clsx(line, row.tap && "hover:bg-elevated/60 focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-mint")}>{inner}</Press>
    {row.switch && <RowSwitch row={row} at={at} />}
    {row.menu && <>{menu.trigger()}{menu.menu}</>}
  </li>;
}

/** A bar that fills. A `live` one moves with the playing song and asks nobody for it. */
function Progress({ block }: { block: Extract<Block, { kind: "progress" }> }) {
  return block.live ? <LiveBar block={block} /> : <Bar block={block} value={block.value} />;
}
function LiveBar({ block }: { block: Extract<Block, { kind: "progress" }> }) {
  const state = useLivePlayer()?.state;
  return <Bar block={block} value={liveValue(block, state?.time, state?.duration)} />;
}
function Bar({ block: { label, text, tone }, value }: { block: Extract<Block, { kind: "progress" }>; value: number }) {
  const percent = Math.round(value * 100);
  return <div><div className="mb-2 flex flex-wrap items-baseline justify-between gap-x-3 text-sm"><p className="font-semibold">{label}</p><span className="tabular-nums text-muted">{text ?? `${percent}%`}</span></div>
    <div role="progressbar" aria-label={label} aria-valuemin={0} aria-valuemax={100} aria-valuenow={percent} className="h-2 overflow-hidden rounded-full bg-hover">
      <div className={clsx("h-full rounded-full transition-[width] duration-500 motion-reduce:transition-none", TONES[tone === "plain" ? "accent" : tone], "bg-current")} style={{ width: `${value * 100}%` }} /></div></div>;
}

/** One series in the accent colour; a bar says its number when pointed at, and all of them to a screen reader. */
function Bars({ block: { title, text, bars } }: { block: Extract<Block, { kind: "bars" }> }) {
  const [shown, setShown] = useState<number | null>(null), most = Math.max(...bars.map(({ value }) => value), 0) || 1, one = shown === null ? undefined : bars[shown], every = Math.ceil(bars.length / 10);
  return <figure aria-label={title ?? "Chart"} onPointerLeave={() => setShown(null)}>
    <figcaption className="mb-3 flex items-baseline justify-between gap-3"><span className="min-w-0">{title && <span className="block text-lg font-bold">{title}</span>}{text && <span className="text-sm text-muted">{text}</span>}</span><span aria-hidden className="min-h-5 text-sm tabular-nums text-muted">{one && `${one.label}: ${one.text}`}</span></figcaption>
    <ul className="flex h-36 items-stretch">{bars.map((bar, index) => <li key={index} className="flex min-w-0 flex-1 flex-col">
      <button type="button" aria-label={`${bar.label}: ${bar.text}`} onPointerEnter={() => setShown(index)} onFocus={() => setShown(index)} onClick={() => setShown(index)} className="flex min-h-0 flex-1 items-end justify-center border-b border-line focus-visible:outline-2 focus-visible:outline-mint">
        <span aria-hidden className={clsx("w-3/4 max-w-8 rounded-t-sm bg-mint transition-opacity", one && shown !== index && "opacity-45")} style={{ height: `${Math.max(bar.value / most * 100, bar.value ? 3 : 0)}%` }} /></button>
      <span aria-hidden className="mt-1.5 truncate text-center text-xs text-muted">{index % every ? "\u00a0" : bar.label}</span></li>)}</ul></figure>;
}

/** Places of a feature. They look like Mint's tabs and are links, because each is a page of its own. */
function PageTabs({ tabs }: { tabs: Extract<Block, { kind: "tabs" }>["tabs"] }) {
  const { feature, current } = useSurface(), row = useRef<HTMLElement>(null), open = `${current?.page}/${current?.item}`;
  // On a phone more tabs than fit are scrolled; the open one is never half outside.
  useEffect(() => {
    const tab = row.current?.querySelector<HTMLElement>("[aria-current]");
    if (row.current && tab) row.current.scrollLeft = tab.offsetLeft - row.current.offsetLeft - (row.current.clientWidth - tab.clientWidth) / 2;
  }, [open]);
  return <nav ref={row} aria-label={feature.name} className="flex min-h-11 min-w-0 gap-1 overflow-x-auto border-b border-line [scrollbar-width:none]">{tabs.map(({ name, page, item }) => {
    const on = current?.page === page && (item === undefined || current.item === item);
    return <Link key={`${page}/${item}`} href={pageHref(feature, page, item)} replace aria-current={on ? "page" : undefined}
      className={clsx("inline-flex min-h-11 shrink-0 items-center rounded-t-control px-4 text-sm font-semibold whitespace-nowrap text-muted hover:text-fg focus-visible:outline-mint", on && "border-b-2 border-action text-fg!")}>{name}</Link>;
  })}</nav>;
}

function Scene({ block: { picture, ratio, alt, spots }, at }: { block: Extract<Block, { kind: "scene" }> } & At) {
  return <div className="relative mx-auto w-full" style={{ maxWidth: `${ratio * 34}rem` }}>
    <FeaturePicture src={picture} alt={alt} ratio={ratio} className="rounded-xl shadow-floating" />
    {spots.map((spot, index) => <span key={index} className="group/spot absolute" style={{ left: `${spot.x * 100}%`, top: `${spot.y * 100}%`, width: `${spot.w * 100}%`, height: `${spot.h * 100}%` }}>
      <Press tap={spot.tap} at={`${at}:s${index}`} label={spot.label} className="absolute inset-0 rounded-lg ring-fg/80 transition-shadow hover:ring-2 focus-visible:outline-none focus-visible:ring-2" />
      <span aria-hidden className={clsx("pointer-events-none absolute left-1/2 z-10 hidden w-max max-w-48 -translate-x-1/2 rounded-md bg-elevated px-2 py-1 text-center text-xs font-semibold text-fg shadow-floating group-hover/spot:block group-focus-within/spot:block", spot.y > 0.2 ? "bottom-full mb-1" : "top-full mt-1")}>{spot.label}</span></span>)}
  </div>;
}

function BlockView({ block, at, small, menu }: { block: Block; small?: boolean; menu?: ReactNode } & At) {
  const { feature, run } = useSurface();
  switch (block.kind) {
    case "hero": {
      const actions = <div className="flex flex-wrap items-center gap-2"><Buttons buttons={block.buttons} at={at} />{menu}</div>, shape = clsx(block.round && "rounded-full!"), art = (className: string) => block.picture ? <TileArt imageUrl={block.picture} className={clsx(className, shape)} eager /> : <FeatureSleeve icon={feature.icon} colors={feature.colors} className={clsx(className, shape)} />;
      if (small) return <div className="flex items-center gap-4">{art("size-24 rounded-lg")}<div className="min-w-0 flex-1">{block.kicker && <p className="text-sm font-semibold text-muted">{block.kicker}</p>}<h2 className="break-words text-xl font-bold tracking-tight">{block.title}</h2>{block.text && <p className="mt-1 text-sm text-muted">{block.text}</p>}{(block.buttons.length > 0 || menu) && <div className="mt-3">{actions}</div>}</div></div>;
      return <div className={clsx("[&>header]:mb-0", block.round && "[&_.collection-hero-art]:rounded-full! [&_.collection-hero-art]:overflow-hidden")}><CollectionHeader title={block.title} eyebrow={block.kicker && <span className="text-sm font-semibold text-muted">{block.kicker}</span>} description={block.text} actions={(block.buttons.length > 0 || menu) && actions} artwork={art("size-full rounded-none")} /></div>;
    }
    case "heading": return <PartHeading title={block.title} text={block.text} button={block.button} at={at} small={small} />;
    case "companion": return <CompanionBlock companion={block.companion} at={at} />;
    case "text": return <RichText text={block.text} className="max-w-prose text-muted" open={(url) => void run.press(`${at}:link`, { do: "web", url })} />;
    case "notice": return <div role={block.tone === "danger" || block.tone === "warn" ? "alert" : "status"} className={`${featureCardClass} flex items-start gap-3 p-4 sm:px-5`}>
      <FeatureGlyph icon={block.icon ?? (block.tone === "good" ? "check" : block.tone === "plain" ? "bell" : block.tone === "accent" ? "sparkles" : "shield")} className={clsx("mt-0.5 size-5 shrink-0", ICON_TONES[block.tone])} />
      <div className="min-w-0 flex-1">{block.title && <p className="font-bold">{block.title}</p>}<p className={clsx("text-sm leading-relaxed", block.title && "text-muted")}>{block.text}</p>{block.button && <div className="mt-3"><ButtonView button={block.button} at={`${at}:b`} /></div>}</div></div>;
    case "scene": return <Scene block={block} at={at} />;
    case "cards": {
      const { title, text, cards } = block;
      if (block.as === "shelf" && title) return <div className="[&>.shelf]:mt-0"><Shelf id={at} title={title} subtitle={text}>{cards.map((card, index) => <Cover key={index} card={card} at={`${at}:c${index}`} />)}</Shelf></div>;
      return <section><PartHeading title={title} text={text} at={at} small={small} />
        {block.as === "feature" ? <ul className="feature-row -mx-1 flex snap-x gap-3 overflow-x-auto px-1 [scrollbar-width:none] sm:gap-4">{cards.map((card, index) => <LeadCard key={index} card={card} at={`${at}:c${index}`} />)}</ul>
          : <ul className={clsx("feature-grid -mx-2 grid-cols-[repeat(auto-fill,minmax(min(42%,9.5rem),1fr))]", block.as === "shelf" ? "max-md:flex max-md:overflow-x-auto max-md:[scrollbar-width:none] md:grid [&>li]:max-md:w-[min(42vw,11.5rem)] [&>li]:max-md:shrink-0" : "grid")}>{cards.map((card, index) => <Cover key={index} card={card} at={`${at}:c${index}`} />)}</ul>}</section>;
    }
    case "rows": return <section><PartHeading title={block.title} at={at} small={small} /><ul className={`${featureCardClass} divide-y divide-line/50`}>{block.rows.map((row, index) => <RowView key={index} row={row} at={`${at}:r${index}`} />)}</ul></section>;
    case "songs": return <section><PartHeading title={block.title} at={at} small={small} /><FeatureSongs title={block.title} songs={block.songs} numbered={block.numbered} at={at} /></section>;
    case "stats": return <dl className={clsx("grid gap-2 sm:gap-3", block.stats.length === 3 ? "grid-cols-3" : small ? "grid-cols-2" : "grid-cols-2 sm:grid-cols-3", !small && (block.stats.length > 4 ? "lg:grid-cols-6" : block.stats.length === 4 ? "sm:grid-cols-4" : "lg:grid-cols-3"))}>{block.stats.map(({ value, label, icon, tone }, index) =>
      <div key={index} className={`${featureCardClass} relative flex min-w-0 flex-col p-3 sm:p-4`}><dt className="order-2 mt-1 flex min-w-0 items-center gap-1.5 text-sm text-muted max-sm:leading-snug">{icon && <FeatureGlyph icon={icon} className={clsx("size-4 shrink-0 max-sm:absolute max-sm:right-3 max-sm:top-4", ICON_TONES[tone])} />}<span className="min-w-0 break-words">{label}</span></dt><dd className={clsx("truncate text-2xl font-extrabold tabular-nums tracking-tight", TONES[tone])}>{value}</dd></div>)}</dl>;
    case "progress": return <Progress block={block} />;
    case "bars": return <div className={`${featureCardClass} p-4 sm:p-5`}><Bars block={block} /></div>;
    case "tabs": return <PageTabs tabs={block.tabs} />;
    case "buttons": return <Buttons buttons={block.buttons} at={at} />;
    case "form": { const { kind: _kind, ...form } = block; return <FeatureForm {...form} at={at} />; }
    case "empty": return <div className="flex flex-col items-center px-4 py-12 text-center"><FeatureGlyph icon={block.icon} className="mb-4 size-10 text-muted" /><h2 className="text-xl font-bold">{block.title}</h2>{block.text && <p className="mt-2 max-w-prose text-sm leading-relaxed text-muted">{block.text}</p>}{block.button && <div className="mt-5"><ButtonView button={block.button} at={`${at}:b`} /></div>}</div>;
  }
}

/** The blocks of a page, a panel or a sheet, one below the other in the same order everywhere. */
export function Blocks({ blocks, small = false, name = "", menu }: { blocks: Block[]; /** Beside the player and in a sheet. */ small?: boolean; name?: string; /** Stands with the buttons of the first hero. */ menu?: ReactNode }) {
  const { inSheet } = useSurface(), tight = small || inSheet, gap = tight ? "mt-5" : "mt-8", hero = blocks.findIndex(({ kind }) => kind === "hero");
  return <div className="min-w-0">{blocks.map((block, index) => <div key={`${block.kind}:${index}`} className={clsx("min-w-0", index > 0 && (blocks[index - 1]!.kind === "heading" ? "mt-3" : block.kind === "progress" && blocks[index - 1]!.kind === "progress" ? "mt-5" : gap))}>
    <BlockView block={block} at={`${inSheet ? "sheet:" : ""}${name}${index}`} small={tight} menu={index === hero ? menu : undefined} /></div>)}</div>;
}
