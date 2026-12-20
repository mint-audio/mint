import clsx from "clsx";
import { ChevronLeft, ChevronRight, Heart, Loader2, Play } from "lucide-react";
import { useCallback, useEffect, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { PlaylistCover } from "@/components/artwork";
import Link from "@/browser/link";
import { navigate } from "@/browser/navigation";
import type { PlayerItem } from "@/lib/player-protocol";
import { useActionMenu, type ActionMenuItem } from "./action-menu";
import { MusicItem } from "./music-item";
import { TrackMenuButton, usePlayer } from "./player";

/** Square (or round) cover art; Liked Songs gets its gradient sleeve instead of an image. */
export function TileArt({ imageUrl, artworkUrls, liked = false, round = false, className, eager }: {
  imageUrl: string | null; /** Four albums, for a playlist. */ artworkUrls?: string[]; liked?: boolean; round?: boolean; className?: string; eager?: boolean;
}) {
  if (liked) return <div aria-hidden="true" className={clsx("liked-sleeve grid aspect-square shrink-0 place-items-center overflow-hidden rounded-md", className)}>
    <Heart className="size-2/5 fill-current" />
  </div>;
  return <PlaylistCover urls={artworkUrls ?? (imageUrl ? [imageUrl] : [])} eager={eager} className={clsx(round && "rounded-full!", className)} />;
}

/** The round mint play button revealed on hover/focus (always visible on touch screens). */
export function PlayFab({ label, pending = false, disabled = false, onPlay, className, size = "md" }: {
  label: string; pending?: boolean; disabled?: boolean; onPlay: () => void; className?: string; size?: "sm" | "md";
}) {
  return <button type="button" aria-label={pending ? `Preparing ${label}` : `Play ${label}`} aria-busy={pending || undefined}
    disabled={disabled} onClick={(event) => { event.preventDefault(); event.stopPropagation(); onPlay(); }}
    className={clsx("play-fab grid place-items-center rounded-full bg-mint text-mint-ink shadow-floating transition duration-200 hover:scale-105 hover:bg-mint-strong",
      "focus-visible:translate-y-0 focus-visible:opacity-100 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-mint",
      "group-hover:translate-y-0 group-hover:opacity-100 [@media(hover:none)]:translate-y-0 [@media(hover:none)]:opacity-100",
      "motion-reduce:translate-y-0 motion-reduce:transition-none disabled:cursor-not-allowed disabled:opacity-40",
      pending ? "translate-y-0 opacity-100" : "translate-y-1 opacity-0",
      size === "sm" ? "size-9" : "size-12", className)}>
    {pending ? <Loader2 className={clsx("animate-spin motion-reduce:animate-none", size === "sm" ? "size-4" : "size-5")} aria-hidden />
      : <Play className={clsx("fill-current", size === "sm" ? "size-4" : "size-5")} aria-hidden />}
  </button>;
}

type PlayProps = { onPlay?: () => void; pending?: boolean; disabled?: boolean };
type MenuProps = {
  /** A library album/artist opens the shared player menu; other tiles get Play/Open (plus `menu` items). */
  item?: PlayerItem | null; menu?: ActionMenuItem[] | (() => ActionMenuItem[]);
};
const tileClass = "media-tile group relative min-w-0 rounded-lg p-2 transition-colors hover:bg-hover focus-within:bg-hover motion-reduce:transition-none";
const triggerClass = "absolute right-1 top-1 z-10 size-9! bg-bg/70 text-fg backdrop-blur-sm";

/** Right-click, keyboard and "⋯" menus for a cover tile. */
export function Tile({ href, title, onPlay, disabled, item, menu, className = tileClass, children }: {
  href: string; title: string; children: ReactNode; className?: string;
} & PlayProps & MenuProps) {
  const player = usePlayer();
  const actions = useActionMenu(title, () => [
    ...(onPlay ? [{ label: "Play", onSelect: onPlay, disabled }] : []),
    { label: "Open", onSelect: () => navigate(href) },
    ...(typeof menu === "function" ? menu() : menu ?? []),
  ]);
  if (item && player) return <MusicItem as="li" item={item} className={clsx("group relative", className)}>
    {children}
    <span className={clsx(triggerClass, "grid place-items-center rounded-full opacity-100 sm:opacity-0 sm:group-hover:opacity-100 sm:group-focus-within:opacity-100 [@media(hover:none)]:opacity-100")}>
      <TrackMenuButton item={item} className="size-9!" />
    </span>
  </MusicItem>;
  return <li {...actions.targetProps} className={clsx("group relative", className)}>
    {children}
    {actions.trigger({ className: triggerClass })}
    {actions.menu}
  </li>;
}

/** Cover card: square art with a hover play button, then title and subtitle. */
export function Card({ href, title, subtitle, imageUrl, artworkUrls, liked, onPlay, pending, disabled, item, menu }: {
  href: string; title: string; subtitle?: string | null; imageUrl: string | null; artworkUrls?: string[]; liked?: boolean;
} & PlayProps & MenuProps) {
  return <Tile href={href} title={title} onPlay={onPlay} disabled={disabled} item={item} menu={menu}>
    <div className="media-art relative">
      <TileArt imageUrl={imageUrl} artworkUrls={artworkUrls} liked={liked} className="w-full rounded-lg shadow-floating" />
      {onPlay && <PlayFab label={title} pending={pending} disabled={disabled} onPlay={onPlay} className="absolute bottom-2 right-2 z-10" />}
    </div>
    <Link href={href} className="media-title mt-2 block truncate rounded text-sm font-semibold focus-visible:outline-2 focus-visible:outline-mint">
      <span className="absolute inset-0" aria-hidden="true" />{title}
    </Link>
    <p className="media-sub mt-0.5 truncate text-xs text-muted">{subtitle || "\u00a0"}</p>
  </Tile>;
}

/** Circular artist portrait card; the whole card opens the artist. */
export function ArtistCard({ href, title, subtitle = "Artist", imageUrl, onPlay, pending, disabled, item, menu }: {
  href: string; title: string; subtitle?: string | null; imageUrl: string | null;
} & PlayProps & MenuProps) {
  return <Tile href={href} title={title} onPlay={onPlay} disabled={disabled} item={item} menu={menu}>
    <div className="media-art relative">
      <TileArt imageUrl={imageUrl} round className="w-full shadow-floating" />
      {onPlay && <PlayFab label={title} pending={pending} disabled={disabled} onPlay={onPlay} className="absolute bottom-2 right-2 z-10" />}
    </div>
    <Link href={href} className="media-title mt-2 block truncate rounded text-sm font-semibold focus-visible:outline-2 focus-visible:outline-mint">
      <span className="absolute inset-0" aria-hidden="true" />{title}
    </Link>
    <p className="media-sub mt-0.5 truncate text-xs text-muted">{subtitle || "Artist"}</p>
  </Tile>;
}

const railBase = "-mx-2 overflow-x-auto overscroll-x-contain scroll-smooth snap-x snap-mandatory [scrollbar-width:none] [&::-webkit-scrollbar]:hidden motion-reduce:scroll-auto";

/** Fades each edge that has more content beyond it, so cards dissolve instead of being cut off. */
function fade({ left, right }: { left: boolean; right: boolean }): CSSProperties | undefined {
  if (!left && !right) return undefined;
  const mask = `linear-gradient(to right, transparent 0, #000 ${left ? "2.4rem" : "0px"}, #000 calc(100% - ${right ? "2.4rem" : "0px"}), transparent 100%)`;
  return { maskImage: mask, WebkitMaskImage: mask };
}

/**
 * A titled, horizontally scrollable shelf. `layout="cards"` lays out fixed-width cards; `layout="rows"` lays
 * out compact song rows in columns of three.
 */
export function Shelf({ id, title, subtitle, href, layout = "cards", children }: {
  id: string; title: string; subtitle?: string | null; href?: string | null; layout?: "cards" | "rows"; children: ReactNode;
}) {
  const rail = useRef<HTMLUListElement>(null);
  const [edges, setEdges] = useState({ left: false, right: false });
  const measure = useCallback(() => {
    const element = rail.current;
    if (!element) return;
    const left = element.scrollLeft > 4, right = element.scrollLeft + element.clientWidth < element.scrollWidth - 4;
    setEdges((current) => current.left === left && current.right === right ? current : { left, right });
  }, []);
  useEffect(() => {
    measure();
    const element = rail.current;
    if (!element || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  }, [measure]);
  const scroll = (direction: 1 | -1) => {
    const element = rail.current;
    if (!element) return;
    const reduce = window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;
    element.scrollBy({ left: direction * Math.max(240, element.clientWidth * 0.8), behavior: reduce ? "auto" : "smooth" });
  };
  const headingId = `shelf-${id}`;
  const arrow = "hidden size-8 place-items-center rounded-full bg-elevated text-fg transition-colors hover:bg-hover focus-visible:outline-2 focus-visible:outline-mint disabled:cursor-default disabled:opacity-30 md:grid";
  return <section aria-labelledby={headingId} className="shelf mt-8">
    <div className="mb-2 flex items-end justify-between gap-3">
      <div className="min-w-0">
        {subtitle && <p className="text-xs font-semibold text-muted">{subtitle}</p>}
        <h2 id={headingId} className="truncate text-xl font-bold sm:text-2xl">
          {href ? <Link href={href} className="rounded hover:underline focus-visible:outline-2 focus-visible:outline-mint">{title}</Link> : title}
        </h2>
      </div>
      <div className="flex shrink-0 items-center gap-2">
        {href && <Link href={href} aria-label={`Show all: ${title}`}
          className="inline-flex min-h-11 items-center rounded-full px-2 text-sm font-semibold text-muted hover:text-fg hover:underline focus-visible:outline-2 focus-visible:outline-mint">Show all</Link>}
        <button type="button" className={arrow} aria-label={`Scroll ${title} left`} disabled={!edges.left} onClick={() => scroll(-1)}>
          <ChevronLeft className="size-5" aria-hidden /></button>
        <button type="button" className={arrow} aria-label={`Scroll ${title} right`} disabled={!edges.right} onClick={() => scroll(1)}>
          <ChevronRight className="size-5" aria-hidden /></button>
      </div>
    </div>
    <ul ref={rail} onScroll={measure} aria-labelledby={headingId} style={fade(edges)} className={clsx("shelf-rail", layout === "cards" && "shelf-cards", railBase, layout === "rows"
      ? "grid auto-cols-[min(86vw,24rem)] grid-flow-col grid-rows-3 gap-x-4 [&>li]:min-w-0 [&>li]:snap-start"
      : "flex [&>li]:w-[min(42vw,11.5rem)] [&>li]:shrink-0 [&>li]:snap-start sm:[&>li]:w-44")}>
      {children}
    </ul>
  </section>;
}

/** Placeholder matching a cards shelf, so loading doesn't shift the layout. */
export function ShelfSkeleton({ round = false }: { round?: boolean }) {
  return <div className="mt-8" aria-hidden="true">
    <div className="mb-2 flex min-h-11 items-end"><div className="h-6 w-48 rounded bg-elevated" /></div>
    <div className="-mx-2 flex overflow-hidden">{Array.from({ length: 7 }, (_, index) =>
      <div key={index} className="w-[min(42vw,11.5rem)] shrink-0 p-2 sm:w-44">
        <div className={clsx("aspect-square w-full animate-pulse bg-elevated motion-reduce:animate-none", round ? "rounded-full" : "rounded-lg")} />
        <div className="mt-2 h-4 w-3/4 rounded bg-elevated" />
        <div className="mt-1.5 h-3 w-1/2 rounded bg-elevated" />
      </div>)}</div>
  </div>;
}
