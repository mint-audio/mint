import React, { useMemo } from "react";
import { View } from "react-native";
import type { SongRef } from "@mint/client/feature-ui";
import { SongRow, TrackRow } from "../../ui/rows";
import { Text } from "../../ui/text";
import { s } from "../../ui/theme";
import { useSongs } from "../discover/SongList";
import { refSong, refTrack, usePress, useSurface } from "./surface";

function Saved({ songs, index, at }: { songs: SongRef[]; index: number; at: string }) {
  const { screen } = useSurface(), { busy, press } = usePress(`${at}:${index}`, { do: "play", songs, at: index });
  return <TrackRow screen={screen} track={refTrack(songs[index]!)!} note={songs[index]!.note} working={busy} swipe onPress={press} />;
}

/** Songs of a page: those in the library and those a plugin has look and work the same. */
export function FeatureSongs({ songs, numbered, at }: { songs: SongRef[]; numbered?: boolean; at: string }) {
  const { screen } = useSurface(), found = useMemo(() => songs.flatMap(ref => refSong(ref) ?? []), [songs]), { rows, playAt } = useSongs(screen, found);
  let next = 0;
  return <View>{songs.map((ref, index) => {
    const place = ref.found ? next++ : -1, row = rows[place];
    return <View key={`${ref.track?.id ?? ref.found!.provider_id}:${index}`} style={s.inline}>{numbered && <Text style={[s.rank, { marginLeft: -6 }]}>{index + 1}</Text>}
      <View style={s.grow}>{row ? <SongRow screen={screen} song={row.song} id={row.id} status={row.status} pending={row.pending} track={row.track} note={ref.note} swipe onPress={() => playAt(place)} /> : <Saved songs={songs} index={index} at={at} />}</View></View>;
  })}</View>;
}
