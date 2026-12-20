// The playlists Mint makes for this listener: a row of cards on Home, and the page each one opens.
import React, { useMemo, useState } from "react";
import { ScrollView, Share, View } from "react-native";
import { Text } from "../ui/text";
import { Share as ShareIcon } from "../ui/icons";
import { MIXES, mixFor, mixPath, playsAtOnce, type Mix } from "@mint/client/home";
import { plural } from "@mint/client/library";
import type { StationSong } from "@mint/client/stations";
import { blocked, type Blocks } from "@mint/client/taste";
import { recapName, shareText, type Recap } from "@mint/client/wrapped";
import { RecapStory, WrappedBanner } from "../features/discover/Wrapped";
import { Songs } from "../features/discover/SongList";
import type { Mix as MixSongs, Song } from "../features/discover/data";
import { importSong, useImportStore } from "../features/catalog/imports";
import { stationSong } from "../features/stations/store";
import { s } from "../features/library/styles";
import { usePage } from "../hooks/useRequest";
import { Chip } from "../ui/primitives";
import { FeatureCard, FeatureRow, featureStyles, shelfStyles, type Props } from "../ui/cards";
import { MintCover } from "../ui/cover";
import { skin } from "../ui/looks";
import { ActionIcon, CollectionHeader, Loading } from "../ui/headers";
import { colors as c } from "../ui/theme";
import { useWash } from "../ui/wash";

/** Songs from the library come as `items`; New for you lists catalog songs, like a station. */
type MixData = Partial<MixSongs> & Recap & { songs?: StationSong[] };
const mixSongs = ({ items, songs }: MixData): Song[] => songs?.map(stationSong)
  ?? (items ?? []).map(({ item: { id, ...track } }) => ({ ...track, library: { trackId: id, stage: "ready" } }));

export function MixCards({ screen, mixes }: Props & { mixes?: string[] }) {
  const [pending, setPending] = useState<string>();
  const store = useImportStore();
  const shown = MIXES.filter(mix => mixes?.includes(mix.id));
  if (!shown.length) return null;
  const play = async (mix: Mix) => {
    setPending(mix.id);
    try {
      const data = await screen.client.request<MixData>(mixPath(mix.id));
      const songs = mixSongs(data).filter(song => song.context), imports = songs.map(importSong);
      if (data.items?.length) screen.player.play(data.items.map(row => row.item));
      else if (songs.length) store?.playSet(imports, song => songs[imports.indexOf(song)]!.context!);
      else screen.notify(mix.empty);
    } catch { screen.notify(`Couldn’t play ${mix.title}. Try again.`); }
    finally { setPending(undefined); }
  };
  return <View style={shelfStyles.shelf}>
    <Text accessibilityRole="header" style={[shelfStyles.shelfTitle, skin()?.section, { marginBottom: 14 }]}>Made for you</Text>
    <FeatureRow>
      {shown.map(mix => <FeatureCard key={mix.id} kicker="Made for you" title={mix.title} text={mix.text} colors={mix.colors}
        art={<MintCover cover={mix.cover} size={136} radius={12} />} pending={pending === mix.id}
        onPress={() => screen.go({ kind: "mix", id: mix.id, title: mix.title })} onPlay={screen.offline || !playsAtOnce(mix) ? undefined : () => void play(mix)} />)}
    </FeatureRow>
  </View>;
}

export function MixPage({ screen }: Props) {
  const mix = mixFor(screen.route.id);
  const recap = mix.id === "recap";
  const [period, setPeriod] = useState<string>();
  const page = usePage<MixData>(screen.client, mixPath(mix.id, period));
  const report = page.data?.report;
  // A song blocked from its menu leaves the mix at once.
  const { exclusions, excludedArtists } = screen.client.read<Blocks>("get:/api/music/preferences") ?? {};
  const blocks = JSON.stringify({ exclusions, excludedArtists });
  const songs = useMemo(() => {
    const hidden: Blocks = JSON.parse(blocks);
    return mixSongs(page.data ?? {}).filter(song => !blocked(hidden, { id: (song.library ?? song.listed)?.trackId, artist: song.artist }));
  }, [page.data, blocks]);
  useWash({ colors: [mix.colors[0], mix.colors[1], mix.colors[0]] });
  return <Songs screen={screen} songs={songs} onward={mix.id === "weekly"}
    footer={!page.data ? <Loading page={page} label="Songs" /> : !songs.length ? <Text style={[s.muted, { paddingHorizontal: 16 }]}>{mix.empty}</Text> : null}
    header={(play, playable) => <View style={[s.section, { paddingHorizontal: 16 }]}>
      <CollectionHeader cover={mix.cover} title={mix.title} byline="Mint" meta={["Made for you", page.data && plural(songs.length, "song")].filter(Boolean).join(" · ")}
        description={mix.text} disabled={!playable || screen.offline} onPlay={() => play()} onShuffle={() => play(true)}>
        {recap && report && <ActionIcon label="Share your listening" onPress={() => void Share.share({ message: shareText(report, recapName(report, page.data?.period)) }).catch(() => {})}>
          <ShareIcon size={22} color={c.muted} /></ActionIcon>}
      </CollectionHeader>
      {recap && <WrappedBanner screen={screen} always />}
      {mix.choices && <View style={s.wrap}>{mix.choices.map(({ id, label }) => <Chip key={id} label={label} active={(period ?? page.data?.period) === id} onPress={() => setPeriod(id)} />)}</View>}
      {recap && <RecapStory screen={screen} report={report} />}
    </View>} />;
}
