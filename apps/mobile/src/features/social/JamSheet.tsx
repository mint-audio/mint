// Jams from Now Playing: start one with the current song, then show the invite to the people around you.
import React, { useContext } from "react";
import { Pressable, View } from "react-native";
import { Text } from "../../ui/text";
import { KeyRound, Users } from "../../ui/icons";
import type { Route } from "../../types";
import { LiveContext, useLivePlayer } from "../../navigation/live";
import { Button } from "../../ui/primitives";
import { transportStyles } from "../../ui/player";
import { Sheet, SheetRow } from "../../ui/sheets";
import { colors } from "../../ui/theme";
import { Invite, People, s } from "./controls";
import { JamContext } from "./jam";
import { InviteByName } from "./people";

/** In the player: mint, with how many are listening, while in a Jam. */
export function JamButton({ onPress, size = 26, ink = colors.text }: { onPress(): void; size?: number; ink?: string }) {
  const jam = useContext(JamContext)?.jam;
  return <Pressable accessibilityRole="button" accessibilityLabel={jam ? `Open Jam, ${jam.members.length} listening` : "Start a Jam"}
    onPress={onPress} style={({ pressed }) => [transportStyles.device, { flexShrink: 0 }, pressed && { opacity: 0.6 }]}>
    <Users size={size} color={jam ? colors.mint : ink} strokeWidth={jam ? 2.4 : 2} />
    {jam && <Text style={s.accent}>{jam.members.length}</Text>}
  </Pressable>;
}

/** What is playing goes along into the Jam, from where it is. */
export function StartJam() {
  const { start, busy, error, retry } = useContext(JamContext)!;
  const player = useLivePlayer();
  return <>
    {error && <>
      <Text accessibilityLiveRegion="polite" style={s.hint}>{error}</Text>
      <Button label="Try again" disabled={busy} onPress={retry} />
    </>}
    <Button label={busy ? "One moment…" : "Start a Jam"} primary disabled={busy || !!error} onPress={() => void start(player)} />
  </>;
}

export function JamSheet({ go, close }: { go(route: Route): void; close(): void }) {
  const { jam, busy } = useContext(JamContext)!;
  const { offline, client, player } = useContext(LiveContext)!;
  const open = () => {
    close();
    go({ kind: "social", title: "Jams & Blends" });
  };
  if (offline) return <Sheet close={close} title="Listen together">
    <Text style={[s.hint, s.sheet, { textAlign: "center" }]}>Connect to Mint to use Jams.</Text>
  </Sheet>;
  if (!jam) return <Sheet close={close} title="Listen together">
    <View style={s.sheet}>
      <Text style={[s.hint, { textAlign: "center" }]}>
        {player.current ? `Start with ${player.current.title}. ` : ""}Everyone who joins hears the same song at the same time and can add their own.
      </Text>
      <StartJam />
    </View>
    <SheetRow icon={<KeyRound size={24} color={colors.strong} />} label="Join with a code" onPress={open} />
  </Sheet>;
  return <Sheet close={close}>
    <View style={s.sheet}>
      <Invite kind="Jam" server={client.server} name={jam.name} code={jam.code} busy={busy} />
      <InviteByName kind="jam" id={jam.id} inside={jam.members} />
      <People people={jam.members} />
      <Button label="Open Jam" onPress={open} />
    </View>
  </Sheet>;
}
