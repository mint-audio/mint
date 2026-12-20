import { Loader2, Share2 } from "lucide-react";
import { useState } from "react";
import type { Mix } from "@mint/client/home";
import { artworkUrl, recapName, recapSlide, recapStats, shareText, type Recap, type RecapPeriod, type WrappedReport } from "@mint/client/wrapped";
import { ArtistCard } from "@/components/app/shelf";
import { useToast } from "@/components/ui/toast";
import { WrappedBanner } from "./wrapped";
import { shareSlides } from "./wrapped-share";

export function MixChoices({ choices, shown, busy, onPick }: { choices: NonNullable<Mix["choices"]>; shown?: string; busy: boolean; onPick: (choice: string) => void }) {
  return <div role="group" aria-label="Show" aria-busy={busy} className="mb-6 flex flex-wrap items-center gap-2">
    {choices.map(({ id, label }) => <button key={id} type="button" aria-pressed={shown === id} onClick={() => onPick(id)}
      className={`min-h-11 rounded-full px-4 text-sm font-semibold focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-mint ${shown === id ? "bg-mint text-mint-ink" : "bg-elevated hover:bg-hover"}`}>{label}</button>)}
    {busy && <Loader2 className="size-5 animate-spin text-muted motion-reduce:animate-none" aria-hidden />}
  </div>;
}

/** The numbers and artists above the top songs of "Your listening", and the way into Wrapped. */
export function RecapStory({ recap: { report } }: { recap: Recap }) {
  return <>
    <WrappedBanner always />
    {report && <>
      <dl className="mb-8 grid max-w-2xl grid-cols-3 gap-2 sm:gap-4">
        {recapStats(report).map(({ value, label }, index) => <div key={label} className="flex flex-col-reverse rounded-2xl p-4 text-white shadow-floating sm:p-5" style={{ backgroundImage: STATS[index] }}>
          <dt className="text-sm font-semibold text-white/85">{label}</dt>
          <dd className="text-2xl font-extrabold tracking-tight tabular-nums sm:text-4xl">{value}</dd>
        </div>)}
      </dl>
      {report.topArtists.length > 0 && <section aria-labelledby="recap-artists" className="mb-8">
        <h2 id="recap-artists" className="mb-3 text-xl font-bold sm:text-2xl">Top artists</h2>
        <ul className="grid grid-cols-3 gap-2 sm:grid-cols-5">
          {report.topArtists.map((artist) => <ArtistCard key={artist.name} href={artist.id ? `/app/library/artists/${encodeURIComponent(artist.id)}?type=album` : "/app/library?type=artist"}
            title={artist.name} subtitle={artist.plays === 1 ? "1 play" : `${artist.plays} plays`} imageUrl={`${artworkUrl(artist.trackId)}?variant=artist`} />)}
        </ul>
      </section>}
      {report.topSongs.length > 0 && <h2 className="mb-3 text-xl font-bold sm:text-2xl">Top songs</h2>}
    </>}
  </>;
}
const STATS = ["linear-gradient(135deg, #e0408f, #8b3df0)", "linear-gradient(135deg, #8b3df0, #2f5df4)", "linear-gradient(135deg, #f0562e, #d9307f)"];

export function ShareRecap({ report, period }: { report: WrappedReport; period?: RecapPeriod }) {
  const { showToast } = useToast();
  const [busy, setBusy] = useState(false);
  const share = async () => {
    setBusy(true);
    try {
      if (await shareSlides([recapSlide(report, period)], report, shareText(report, recapName(report, period))) === "downloaded") showToast("Saved to your device", "success");
    } catch { showToast("Couldn’t make the picture. Try again.", "error"); }
    finally { setBusy(false); }
  };
  return <button type="button" aria-label="Share your listening" disabled={busy} onClick={() => void share()}
    className="grid size-11 place-items-center rounded-full text-muted hover:bg-hover hover:text-fg focus-visible:outline-2 focus-visible:outline-mint disabled:opacity-40"><Share2 className="size-5" aria-hidden /></button>;
}
