"use client";

import { useEffect, useState } from "react";
import { createPortal } from "react-dom";
import { Check } from "lucide-react";
import { END_OF_SONG, sleepChoices, sleepLabel } from "@mint/client/sleep";
import type { PlayerState } from "@/lib/player-protocol";
import { Dialog } from "../ui/interactive";
import { useToast } from "../ui/toast";
import { useAccountPlayback } from "./account-playback";
import { usePlayer, type TrackMenuOptions } from "./player";

const event = "mint:sleep-timer";

/** For the menu of the song that is on; nothing when the device playing it has no timer. */
export function sleepMenu({ sleepAt }: Pick<PlayerState, "sleepAt">): TrackMenuOptions | undefined {
  return sleepAt === undefined ? undefined : { extraActions: [{ label: sleepAt ? `Sleep timer · ${sleepLabel(sleepAt)}` : "Sleep timer",
    onSelect: () => window.dispatchEvent(new Event(event)) }] };
}

/** Sets the timer of whichever device is playing. */
export function SleepTimerHost() {
  const player = usePlayer()!, account = useAccountPlayback(), { showToast } = useToast();
  const [open, setOpen] = useState(false);
  useEffect(() => {
    const show = () => setOpen(true);
    window.addEventListener(event, show);
    return () => window.removeEventListener(event, show);
  }, []);
  if (!open) return null;
  const remote = account && !account.here ? account : null;
  const { sleepAt } = remote?.state ?? player.state, command = remote?.control ?? player.command;
  const choose = async (value: number) => {
    setOpen(false);
    if (await command({ action: "sleep", value }) && value) {
      showToast(value === END_OF_SONG ? "Music stops after this song" : `Music stops in ${value} minutes`, "success");
    }
  };
  const row = "flex min-h-12 w-full items-center justify-between rounded-control px-3 text-left font-semibold hover:bg-hover focus-visible:outline-2 focus-visible:outline-mint";
  // On the body: the player and the page behind it take turns being inert.
  return createPortal(<Dialog open onOpenChange={setOpen} title="Sleep timer" className="max-w-sm">
    <p role="status" className="mb-2 text-sm text-muted">{[remote && `On ${remote.deviceName}`, sleepAt ? sleepLabel(sleepAt) : "Music fades out and stops"].filter(Boolean).join(" · ")}</p>
    {sleepChoices.map(({ value, label }) => <button key={value} type="button" className={row} onClick={() => void choose(value)}>
      {label}{value === END_OF_SONG && sleepAt === END_OF_SONG && <Check className="size-5 text-mint" aria-label="On" />}
    </button>)}
    {!!sleepAt && <button type="button" className={`${row} text-mint`} onClick={() => void choose(0)}>Turn off</button>}
  </Dialog>, document.body);
}
