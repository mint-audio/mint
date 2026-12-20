import React from "react";
import { Check, Moon, MoonStar } from "../../ui/icons";
import { END_OF_SONG, sleepChoices, sleepLabel } from "@mint/client/sleep";
import { Sheet, SheetRow } from "../../ui/sheets";
import { colors } from "../../ui/theme";
import { useLivePlayer } from "../../navigation/live";
import type { NativePlayer } from "./engine";

/** Sets the sleep timer of whichever device is playing. */
export function SleepSheet({ close }: { close(): void }) {
  const { sleep, sleepAt, device } = useLivePlayer() as NativePlayer;
  const pick = (value: number) => { sleep?.(value); close(); };
  return <Sheet close={close} title={device ? `Sleep timer on ${device.name}` : "Sleep timer"}>
    {!!sleepAt && <SheetRow icon={<MoonStar size={24} color={colors.mint} />} label="Turn off" detail={sleepLabel(sleepAt)} active onPress={() => pick(0)} />}
    {sleepChoices.map(({ value, label }) => <SheetRow key={value} icon={<Moon size={24} color={colors.strong} />} label={label} onPress={() => pick(value)}
      trailing={value === END_OF_SONG && sleepAt === END_OF_SONG ? <Check size={20} color={colors.mint} /> : null} />)}
  </Sheet>;
}
