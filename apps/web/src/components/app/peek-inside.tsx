"use client";
import { useEffect, useState } from "react";
import type { Origin } from "@mint/client/plugins";
import type { Also } from "@mint/client/plugin-links";
import { WhyThisOne } from "@/browser/song-sources";
import { openVersions, useVersionsOffered } from "@/browser/song-versions";
import { Dialog } from "@/components/ui/interactive";
import { Artwork } from "../artwork";
import { useLivePlayer } from "./player";
import { OriginDetails } from "./song-origin";
import { RecordingInsights } from "./track-analysis";

type Peek = { id: string; title: string; artist?: string; thumb?: string; /** Given for a song that isn't in the library yet, about which Mint knows nothing else. */ origin?: Origin | null; also?: readonly Also[] };
const event = "mint:peek-inside";

/** Opens the "Peek inside" dialog for a library track from anywhere. */
export function openPeek(track: Peek) {
  window.dispatchEvent(new CustomEvent<Peek>(event, { detail: { id: track.id, title: track.title, artist: track.artist, thumb: track.thumb, origin: track.origin, also: track.also } }));
}

export function PeekInsideHost() {
  const player = useLivePlayer();
  const [peek, setPeek] = useState<Peek | null>(null);
  const [open, setOpen] = useState(false);
  useEffect(() => {
    const handler = (e: Event) => { setPeek((e as CustomEvent<Peek>).detail); setOpen(true); };
    window.addEventListener(event, handler);
    return () => window.removeEventListener(event, handler);
  }, []);
  const versions = useVersionsOffered(open && !!peek && !peek.origin && !peek.also?.length);
  if (!peek) return null;
  const playing = player?.state.track?.id === peek.id, details = !!peek.origin || !!peek.also?.length;
  return <Dialog open={open} onOpenChange={setOpen} title={details ? "Song details" : "Peek inside"} className="peek-inside max-h-[min(94dvh,64rem)] w-[min(calc(100%-2rem),44rem)] p-7 [&>header>h2]:text-2xl [&>header>h2]:font-extrabold [&>header>h2]:tracking-tight">
    <div className="-mt-2 mb-5 flex items-center gap-3">
      <Artwork key={peek.thumb ?? peek.id} track={{ artworkUrl: peek.thumb ?? "" }} className="size-14 shrink-0 rounded-lg" />
      <div className="min-w-0"><p className="truncate font-bold">{peek.title}</p>{peek.artist && <p className="truncate text-sm text-muted">{peek.artist}</p>}</div>
    </div>
    {!details && open && <WhyThisOne key={`why:${peek.id}`} id={peek.id} close={() => setOpen(false)}
      onVersions={versions ? () => { setOpen(false); openVersions({ title: peek.title, song: peek.id }); } : undefined} />}
    {details ? <OriginDetails origin={peek.origin ?? null} also={peek.also} /> : open && <RecordingInsights key={peek.id} id={peek.id} timeMs={playing ? player?.state.time : undefined}
      onSeek={playing && player ? (value) => void player.command({ action: "seek", value }) : undefined} />}
  </Dialog>;
}
