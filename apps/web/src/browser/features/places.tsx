import clsx from "clsx";
import { MoreHorizontal, Puzzle } from "lucide-react";
import { pluginPath } from "@mint/client/links";
import { featurePlaces, placeRoom, splitPlaces, type FeaturePlace } from "@mint/client/features";
import { useActionMenu } from "@/components/app/action-menu";
import { useTheme } from "@/lib/theme";
import Link from "../link";
import { navigate, usePathname } from "../navigation";
import { useFeatures } from "./api";
import { FeatureGlyph } from "./icons";
import { FeatureSleeve } from "./picture";

const look = (on: boolean) => clsx("flex min-h-12 w-full items-center justify-center gap-4 rounded-xl px-2 text-sm font-semibold transition-colors lg:justify-start lg:px-4", on ? "bg-elevated text-fg" : "text-muted hover:bg-surface hover:text-fg");
/** A feature with one entry is marked on all of its pages. */
const here = (path: string, { feature, page }: FeaturePlace) => `${path}/`.startsWith(`${feature.pages.filter(({ menu, admin }) => menu && !admin).length > 1 ? pluginPath(feature.id, page.id) : pluginPath(feature.id, "").replace(/\/$/, "")}/`);
const href = ({ feature, page }: FeaturePlace) => pluginPath(feature.id, page.id);
const Dot = ({ on }: { on: boolean }) => on && <span className="ml-auto size-2 shrink-0 rounded-full bg-mint max-lg:absolute max-lg:right-3 max-lg:top-3"><span className="sr-only">New messages</span></span>;

function More({ places, label }: { places: FeaturePlace[]; label: string }) {
  const path = usePathname(), on = places.some((place) => here(path, place)), menu = useActionMenu(label, places.map((place) => ({ label: place.name, onSelect: () => navigate(href(place)) })));
  const Icon = label === "More" ? MoreHorizontal : Puzzle;
  return <><a href={href(places[0]!)} role="button" data-place="plugin" data-label={label} aria-label={label} aria-haspopup="menu" aria-current={on ? "page" : undefined} className={clsx("relative", look(on))} onClick={(event) => { event.preventDefault(); const { left, bottom } = event.currentTarget.getBoundingClientRect(); menu.open({ x: left, y: bottom + 4 }, event.currentTarget); }}>
    <Icon className="size-5 shrink-0" aria-hidden /><span className="place-name hidden lg:inline">{label}</span><Dot on={places.some(({ feature }) => feature.unseen > 0)} /></a>{menu.menu}</>;
}
function Place({ place }: { place: FeaturePlace }) {
  const on = here(usePathname(), place);
  return <Link href={href(place)} data-place="plugin" data-label={place.name} aria-label={place.name} aria-current={on ? "page" : undefined} className={clsx("relative", look(on))}>
    <FeatureGlyph icon={place.icon} className="size-5 shrink-0" /><span className="place-name hidden min-w-0 truncate lg:inline">{place.name}</span><Dot on={place.feature.unseen > 0} /></Link>;
}

/** Beside Your Library. Themes with one row of places have room for one entry; Pocket's pad has none, so there it is with the account. */
export function FeaturePlaces({ account = false }: { account?: boolean }) {
  const room = placeRoom(useTheme().theme), places = featurePlaces(useFeatures());
  if (!places.length || room.account !== account) return null;
  const { shown, more } = splitPlaces(places, room.most), label = shown.length ? "More" : "Plugins";
  if (account) return shown[0] ? <Place place={shown[0]} /> : <More places={more} label={label} />;
  return <>{shown.map((place) => <li key={href(place)}><Place place={place} /></li>)}{more.length > 0 && <li><More places={more} label={label} /></li>}</>;
}

/** On a phone's browser there is no sidebar: the Library page leads there. */
export function FeatureTiles({ grid }: { grid: boolean }) {
  return featurePlaces(useFeatures()).map((place) => <li key={href(place)} className="md:hidden"><Link href={href(place)} className={clsx("group flex rounded-2xl p-2 transition-colors hover:bg-hover focus-visible:outline-2 focus-visible:outline-mint", grid ? "flex-col gap-2" : "items-center gap-3")}>
    <FeatureSleeve icon={place.icon} colors={place.feature.colors} className={clsx("rounded-xl", grid ? "w-full" : "size-14")} />
    <span className="min-w-0"><span className="block truncate text-sm font-semibold">{place.name}</span><span className="block truncate text-xs text-muted">{place.name === place.feature.name ? "Plugin" : place.feature.name}</span></span></Link></li>);
}
