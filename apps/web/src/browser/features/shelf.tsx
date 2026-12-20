import clsx from "clsx";
import { Disc3, Heart } from "lucide-react";
import { useEffect } from "react";
import { appPath } from "@mint/client/app-page";
import { featureShelfPath, readShelf, usedFeatures, type Feature, type ShelfCard } from "@mint/client/features";
import { artworkUrl } from "@mint/client/wrapped";
import { timeAgo } from "@/lib/format";
import Link from "../link";
import { useApps } from "./apps";
import { useFeatures } from "./api";
import { useFeatureData } from "./load";

/** The covers of the first songs, as records on top of each other. */
const Records = ({ songs }: { songs: readonly string[] }) => <span aria-hidden className="flex shrink-0">{songs.map((song, n) => <img key={song} src={artworkUrl(song)} alt="" loading="lazy" onError={(event) => { event.currentTarget.style.visibility = "hidden"; }} className="shelf-record size-20 shrink-0 rounded-full object-cover ring-2 ring-black/40 not-first:-ml-9" style={{ zIndex: songs.length - n }} />)}</span>;

function Card({ card, playing, feature }: { card: ShelfCard; playing: boolean; feature: Feature }) {
  return <Link href={appPath(feature.id, card)} className="shelf-card group relative block overflow-hidden rounded-2xl p-4 text-left text-white shadow-raised transition duration-200 hover:scale-[1.02] focus-visible:outline-2 focus-visible:outline-mint motion-reduce:transition-none" style={{ "--mood-from": card.colors[0], "--mood-to": card.colors[1] } as React.CSSProperties}>
    <Records songs={card.songs} />
    <span className="mt-3 flex items-center gap-2"><span className="min-w-0 flex-1"><span className="flex items-center gap-1.5 font-bold"><span className="truncate">{card.title}</span>{card.kept && <Heart className="size-3.5 shrink-0 fill-current" aria-label="Kept" />}</span>
      <span className="block text-sm text-white/80">{[card.text, card.at && timeAgo(new Date(card.at))].filter(Boolean).join(" · ")}</span></span>{(playing || card.busy) && <Disc3 className="size-6 animate-spin motion-reduce:animate-none" aria-label={playing ? "Playing" : "Being made"} />}</span>
  </Link>;
}

/** What plugins made of a playlist, above its songs. Without any there is nothing. */
export const PlaylistShelves = ({ id }: { id: string }) => <>{usedFeatures(useFeatures()).filter(({ shelf }) => shelf).map((feature) => <Shelf key={feature.id} feature={feature} id={id} />)}</>;
function Shelf({ feature, id }: { feature: Feature; id: string }) {
  const { data: shelf, reload } = useFeatureData({ path: featureShelfPath(feature.id, id), key: `${feature.id}/shelf/${id}`, id: feature.id, place: "shelf", read: readShelf }), { playing } = useApps(), on = playing?.feature === feature.id ? playing.now.item : undefined;
  const busy = !!shelf?.cards.some((card) => card.busy);
  useEffect(() => { if (!busy) return; const timer = window.setInterval(reload, 4000); return () => window.clearInterval(timer); }, [busy, reload]);
  return shelf ? <section className="mb-8" aria-label={shelf.title}><h2 className="mb-4 text-xl font-bold sm:text-2xl">{shelf.title}</h2>
    <ul className="grid gap-3 sm:grid-cols-2 lg:grid-cols-3">{shelf.cards.map((card) => <li key={card.id}><Card card={card} feature={feature} playing={!!card.item && on === card.item} /></li>)}</ul></section> : null;
}
