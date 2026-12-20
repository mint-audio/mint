"use client";

import { Users } from "lucide-react";
import { jamBridge, useJamBadge } from "@/lib/jam-bridge";

/** Player-bar entry point: starts a Jam, or opens the current one with a live indicator. */
export function JamButton({ className = "" }: { className?: string }) {
  const jam = useJamBadge();
  return <button type="button" aria-label={jam.active ? `Open Jam${jam.name ? `: ${jam.name}` : ""}, ${jam.members} listening` : "Start a Jam"}
    title={jam.active ? `Jam · ${jam.members} listening` : "Start a Jam"} onClick={() => (jam.active ? jamBridge.open() : jamBridge.start())}
    className={`relative grid size-11 shrink-0 place-items-center rounded-full hover:bg-hover ${jam.active ? "text-mint" : "text-muted hover:text-fg"} ${className}`}>
    <Users className="size-5" aria-hidden />
    {jam.active && <span aria-hidden className="jam-live-dot absolute right-2 top-2 size-2 rounded-full bg-mint ring-2 ring-bg" />}
  </button>;
}

/** Persistent indicator for the sidebar and mobile header: visible only while in a Jam. */
export function JamChip({ compact = false }: { compact?: boolean }) {
  const jam = useJamBadge();
  if (!jam.active) return null;
  return <button type="button" onClick={() => jamBridge.open()} aria-label={`Open Jam${jam.name ? `: ${jam.name}` : ""}`}
    title={`Jam · ${jam.members} listening${jam.canControl ? "" : " · host controls playback"}`}
    className={compact ? "inline-flex size-8 items-center justify-center rounded-full bg-mint/15 text-mint hover:bg-mint/25"
      : "inline-flex min-h-8 items-center gap-2 rounded-full bg-mint/15 px-3 text-xs font-semibold text-mint hover:bg-mint/25"}>
    <span aria-hidden className="jam-live-dot size-2 rounded-full bg-mint" />
    {compact ? <span className="sr-only">Jam</span> : <span className="max-w-32 truncate">Jam · {jam.members}</span>}
  </button>;
}
