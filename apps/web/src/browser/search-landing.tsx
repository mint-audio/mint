import { Clock, X } from "lucide-react";
import clsx from "clsx";
import { Artwork } from "@/components/artwork";
import { navigate } from "./navigation";
import { StationGroups, useStations } from "./stations";
import { searchesText } from "@mint/client/plugins";
import { pickSubtitle, pickVideo, songSearch, type RecentPick } from "@mint/client/search";
import { usePlayer } from "@/components/app/player";
import { useImportStore } from "./imports";
import { PeopleStrip } from "./profiles";
import { PluginHint } from "./plugin-hint";
import { useSources } from "./sources";
import { addPick, clearPicks, removePick, useRecentPicks } from "./search-recents";

function RecentRow({ pick }: { pick: RecentPick }) {
  const player = usePlayer(), store = useImportStore();
  const open = () => {
    addPick(pick);
    if (pick.href) return navigate(pick.href);
    const { id, title, subtitle: artist, thumb } = pick, videoId = pickVideo(pick);
    if (videoId) store?.play([{ videoId, title, importable: true }], 0, { query: songSearch(title, artist) });
    else void player?.command({ action: "play", item: { id, type: "track", title, artist, thumb: thumb ?? undefined } });
  };
  return <li className="group relative">
    <button type="button" onClick={open}
      className="flex w-full items-center gap-3 rounded-lg p-2 pr-12 text-left transition hover:bg-hover focus-visible:outline-2 focus-visible:outline-mint">
      <Artwork track={{ artworkUrl: pick.thumb ?? "" }} className={clsx("size-12 shrink-0 shadow-floating", pick.kind === "artist" ? "rounded-full!" : "rounded-md")} />
      <span className="min-w-0">
        <span className="block truncate font-semibold">{pick.title}</span>
        <span className="block truncate text-sm text-muted">{pickSubtitle(pick)}</span>
      </span>
    </button>
    <button type="button" aria-label={`Remove ${pick.title} from recent searches`} onClick={() => removePick(pick)}
      className="absolute top-1/2 right-2 grid size-9 -translate-y-1/2 place-items-center rounded-full text-muted opacity-100 transition hover:bg-line hover:text-fg focus-visible:outline-2 focus-visible:outline-mint sm:opacity-0 sm:group-hover:opacity-100 sm:group-focus-within:opacity-100">
      <X className="size-4" aria-hidden />
    </button>
  </li>;
}

export function SearchLanding() {
  const picks = useRecentPicks(), sources = useSources(), stations = useStations();
  return <div className="mt-7">
    {!!picks.length && <section aria-label="Recent searches" className="mb-10">
      <div className="mb-2 flex items-center justify-between">
        <h2 className="flex items-center gap-2 text-xl font-bold"><Clock className="size-5 text-muted" aria-hidden />Recent searches</h2>
        <button type="button" onClick={clearPicks} className="min-h-9 rounded-full px-3 text-sm font-semibold text-muted hover:text-fg focus-visible:outline-2 focus-visible:outline-mint">Clear all</button>
      </div>
      <ul className="grid gap-x-4 sm:grid-cols-2 xl:grid-cols-3">
        {picks.slice(0, 6).map((pick) => <RecentRow key={`${pick.kind}:${pick.id}`} pick={pick} />)}
      </ul>
    </section>}
    <PeopleStrip />
    <StationGroups quiet />
    {!picks.length && stations?.length === 0 && <p className="text-muted">{searchesText(sources)}</p>}
    <PluginHint />
  </div>;
}
