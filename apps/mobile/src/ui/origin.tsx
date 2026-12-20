import React from "react";
import { Linking, View } from "react-native";
import { offerFrom, offerLabel, qualityLabel, songChoice, type SongChoice } from "@mint/client/choosing";
import { onlyLibrary, originLines, originOf, PLUGIN_HINT } from "@mint/client/plugins";
import { alsoOf, describedLines, describedOf } from "@mint/client/plugin-links";
import { isAdmin, useSources } from "../features/sources";
import type { Client, ScreenProps, Track } from "../types";
import { usePage } from "../hooks/useRequest";
import { creditedArtists } from "@mint/client/playback";
import { Art, ArtistLine } from "./primitives";
import { Check, Disc3, ExternalLink, FileText, Folder, Globe, Info, UserRound, type LucideIcon } from "./icons";
import { Sheet, SheetRow, sheetStyles } from "./sheets";
import { Text } from "./text";
import { colors, s, styles as themed, tint } from "./theme";

const open = (url: string) => void Linking.openURL(url).catch(() => {});
const link = { color: colors.text, fontWeight: "600", textDecorationLine: "underline" } as const;
const lines = (origin: unknown) => { const known = originOf(origin); return known ? originLines(known) : []; };

/** Where an album, a playlist or an artist came from and its licence, at the end of its page. */
export function OriginLine({ origin }: { origin: unknown }) {
  return <View style={{ paddingHorizontal: 16, paddingTop: 20, gap: 6 }}>
    {lines(origin).map(({ label, text, href }) => <Text key={label} style={s.muted}>{label}{"  "}
      <Text accessibilityRole={href ? "link" : undefined} onPress={href ? () => open(href) : undefined} style={href ? link : { color: colors.text, fontWeight: "600" }}>{text}</Text>
    </Text>)}
  </View>;
}

/** One quiet line, for administrators of a Mint without plugins. */
export function PluginHint({ client }: { client: Client }) {
  const sources = useSources();
  if (!onlyLibrary(sources) || !isAdmin(client)) return null;
  return <Text style={[s.muted, { lineHeight: 20 }]}>{PLUGIN_HINT} <Text accessibilityRole="link" onPress={() => open(`${client.server}/app/manage?tab=plugins`)} style={link}>See plugins</Text></Text>;
}

/** Whose song it is, where it came from and its licence. */
export function SongDetails({ screen: { client, go }, track, close }: { screen: ScreenProps; track: Track; close(): void }) {
  // Only songs in Mint have one, and an older server says nothing.
  const saved = /^[\da-f-]{36}$/i.test(track.id);
  const info = usePage<{ track?: { origin?: unknown; described?: unknown; also?: unknown } }>(client, (track.origin || !track.id) && !saved ? "" : `/api/player/info/${encodeURIComponent(track.id)}`);
  const why = songChoice(usePage<unknown>(client, saved ? `/api/sources/songs/${track.id}` : "").data);
  const known = info.data?.track, also = alsoOf(track.also?.length ? track.also : known?.also);
  const row = (Icon: LucideIcon, label: string, text: string, onPress?: () => void, outside?: boolean) =>
    <SheetRow key={`${label}:${text}`} icon={<Icon size={24} color={colors.strong} />} label={text} detail={label} onPress={onPress}
      trailing={outside ? <ExternalLink size={18} color={colors.muted} /> : undefined} />;
  const visit = (kind: "artist" | "album", id?: string, title?: string) => id ? () => { close(); go({ kind, id, title }); } : undefined;
  return <Sheet close={close} title="Song details" header={<View style={sheetStyles.trackHead}>
      <Art uri={client.url(track.thumb)} size={52} radius={6} />
      <View style={{ flex: 1 }}><Text numberOfLines={2} style={sheetStyles.trackTitle}>{track.title}</Text>
        <ArtistLine explicit={track.explicit} style={sheetStyles.trackArtist}>{track.artist}</ArtistLine></View>
    </View>}>
    {track.artistId ? creditedArtists(track).map(({ id, name }) => row(UserRound, "Artist", name, visit("artist", id, name))) : !!track.artist && row(UserRound, "Artist", track.artist)}
    {!!track.album && row(Disc3, "Album", track.album, visit("album", track.albumId, track.album))}
    {lines(track.origin ?? info.data?.track?.origin).map(({ label, text, href }) =>
      row(label === "Found in" ? Globe : FileText, label, text, href ? () => open(href) : undefined, !!href))}
    {describedLines(describedOf(known?.described), also).map(({ label, text }, index) =>
      <React.Fragment key={index}>{row(label === "Described by" ? Info : Folder, label, text)}</React.Fragment>)}
    {why && <WhyThisOne choice={why} />}
  </Sheet>;
}

/** Why a song's file is from this source, and what the others had. */
export function WhyThisOne({ choice: { reason, quality, offers } }: { choice: SongChoice }) {
  const label = qualityLabel(quality);
  return <View style={w.box}>
    <View style={w.head}><Text accessibilityRole="header" style={w.title}>Why this one?</Text>
      {!!label && <Text style={[w.badge, quality?.lossless && { backgroundColor: colors.mint, color: colors.ink }]}>{label}</Text>}</View>
    <Text style={[s.muted, { lineHeight: 20 }]}>{reason}</Text>
    {offers.length > 1 && offers.map((offer, index) => {
      const from = offerFrom(offer);
      return <View key={index} style={w.offer}>
        <View accessible={offer.taken} accessibilityLabel={offer.taken ? "Taken" : undefined} style={[w.mark, offer.taken && { backgroundColor: colors.mint }]}>{offer.taken && <Check size={16} color={colors.ink} strokeWidth={3} />}</View>
        <View style={{ flex: 1 }}><Text numberOfLines={1} style={w.name}>{offer.name}{!!from && <Text style={s.muted}> · {from}</Text>}</Text>
          <Text style={s.muted}>{offerLabel(offer)}</Text></View>
      </View>;
    })}
  </View>;
}

const w = themed(() => ({
  box: { marginHorizontal: 16, marginTop: 12, marginBottom: 8, padding: 16, borderRadius: 18, backgroundColor: tint(0.07), gap: 8 },
  head: { flexDirection: "row", flexWrap: "wrap", alignItems: "center", justifyContent: "space-between", gap: 8 },
  title: { color: colors.strong, fontSize: 17, fontWeight: "800" },
  badge: { backgroundColor: tint(0.14), color: colors.strong, fontSize: 12, fontWeight: "800", borderRadius: 12, overflow: "hidden", paddingHorizontal: 10, paddingVertical: 4 },
  offer: { flexDirection: "row", alignItems: "center", gap: 12, minHeight: 48 },
  mark: { width: 24, height: 24, borderRadius: 12, alignItems: "center", justifyContent: "center", backgroundColor: tint(0.12) },
  name: { color: colors.strong, fontSize: 15, fontWeight: "700" },
}));
