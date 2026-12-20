// One artist page for every artist: popular songs, releases and related artists from the catalog,
// plus the albums already in your library. Falls back to library songs when the catalog has no match.
import React, { useState } from "react";
import { Pressable, View } from "react-native";
import { Text } from "../ui/text";
import { Play, Radio, Shuffle } from "../ui/icons";
import { canFollow, canRadio, onlyLibrary } from "@mint/client/plugins";
import { artistReleases, mayHaveMore, releaseType } from "@mint/client/releases";
import { artistPlaysPath, artistPlaysText } from "@mint/client/wrapped";
import { s, colors } from "../ui/theme";
import { useWash } from "../ui/wash";
import { ArtistHero, Feature, Heading, Loading, Pill } from "../ui/headers";
import { Cards, type Props } from "../ui/cards";
import { catalog, encode, localTiles, providerSong, providerTiles, type Artist as CatalogArtist, type LocalPage, type Mix, type SongPage } from "../features/discover/data";
import { FollowButton, Songs } from "../features/discover/SongList";
import { useSources } from "../features/sources";
import { ArtistParts } from "../features/plugins/artist";
import { OriginLine } from "../ui/origin";
import { useRadio } from "../features/catalog/radio";
import { usePage } from "../hooks/useRequest";
import { fromLocal } from "./SearchScreen";

const catalogId = /^(?:MPLA)?UC[A-Za-z0-9_-]{1,124}$/;

function SectionHeading({ title, action, onAction }: { title: string; action: string; onAction?: () => void }) {
  return <View style={[s.space, { flexDirection: "row", alignItems: "baseline", justifyContent: "space-between", marginTop: 28 }]}>
    <Text accessibilityRole="header" style={s.heading}>{title}</Text>
    {onAction && <Pressable accessibilityRole="button" accessibilityLabel={`${action}: ${title}`} onPress={onAction} hitSlop={10}>
      <Text style={{ color: colors.mint, fontSize: 15, fontWeight: "700" }}>{action}</Text>
    </Pressable>}
  </View>;
}

export function Artist({ screen }: Props) {
  const { client, route } = screen;
  const id = route.id ?? "";
  const remoteOnly = catalogId.test(id), linked = !onlyLibrary(useSources());
  const path = `/api/player/catalog?kind=artist&id=${encode(id)}&size=500`;
  const local = usePage<LocalPage>(client, remoteOnly ? "" : `${path}&type=track`);
  const albums = usePage<LocalPage>(client, remoteOnly ? "" : `${path}&type=album`);
  const name = local.data?.title || route.title || "";
  const link = usePage<{ browseId: string | null }>(client, remoteOnly || !local.data || !linked ? "" : `/api/music/library/artist-link?name=${encode(name)}`);
  const browseId = remoteOnly ? id : link.data?.browseId ?? "";
  const remote = usePage<CatalogArtist>(client, browseId ? `${catalog}/artist/${encode(browseId)}` : "");
  const [all, setAll] = useState(false);
  const full = usePage<SongPage>(client, browseId && all ? `${catalog}/artist/${encode(browseId)}/songs` : "");
  const radio = useRadio(screen);
  const artist = remote.data;
  // Counted under the name the library uses, which the catalog may spell differently.
  const playedAs = local.data?.title || artist?.name;
  const plays = usePage<Mix & { plays: number }>(client, playedAs ? artistPlaysPath(playedAs) : "").data;
  const playsText = artistPlaysText(plays);
  const loading = remoteOnly ? remote : local;
  const tracks = local.data?.items ?? [];
  const image = artist?.thumbnail_url ?? (tracks[0] ? `/api/artwork/${tracks[0].id}?variant=artist` : undefined);
  useWash({ uri: image && client.url(image) });
  if (!loading.data) return <View style={{ paddingTop: 120 }}><Loading page={loading} label="Artist" /></View>;

  const items = all ? full.data?.songs ?? [] : artist?.items.filter(item => item.kind === "song") ?? [];
  const songs = artist ? items.map(row => providerSong(row, { artistId: browseId })) : tracks.map(fromLocal);
  const title = artist?.name || name || "Artist";
  // Only releases that can be opened, so a card never goes missing after it is chosen.
  const releases = artistReleases(artist?.items.filter(item => providerTiles([item], "album").length) ?? []);
  const { latest } = releases;
  const off = screen.offline;
  return <Songs screen={screen} songs={songs} ranked header={(play, playable) => <>
    <ArtistHero uri={client.url(image)} title={title} disabled={!playable} onPlay={() => play()}>
      <Pill label="Shuffle" icon={<Shuffle size={16} color={colors.strong} strokeWidth={2.2} />} disabled={!playable} onPress={() => play(true)} />
      {(canRadio(browseId) && browseId || tracks[0]) && <Pill label="Radio" icon={<Radio size={16} color={colors.strong} strokeWidth={2.2} />} disabled={off}
        onPress={() => void radio(browseId && canRadio(browseId) ? { artist: browseId } : { track: tracks[0] })} />}
      {!!browseId && artist && canFollow(browseId) && <FollowButton screen={screen} artist={{ id: browseId, name: title, thumbnailUrl: artist.thumbnail_url }} />}
    </ArtistHero>
    {playsText && <Pressable accessibilityRole="button" accessibilityLabel={`${playsText}. Play your top songs by ${title}`} disabled={off} hitSlop={6}
      onPress={() => screen.player.play(plays!.items.map(({ item }) => item))}
      style={({ pressed }) => [{ flexDirection: "row", alignItems: "center", alignSelf: "flex-start", gap: 8, paddingHorizontal: 20, paddingVertical: 8 }, pressed && { opacity: 0.6 }]}>
      {!off && <Play size={13} color={colors.strong} fill={colors.strong} />}<Text style={s.muted}>{playsText}</Text>
    </Pressable>}
    {latest && <Feature uri={client.url(latest.thumbnail_url)} kicker="Latest release" title={latest.title} detail={[releaseType(latest), latest.year].filter(Boolean).join(" · ")}
      onPress={() => screen.go({ kind: "album", id: latest.provider_id, title: latest.title })} />}
    <SectionHeading title={all ? "All songs" : "Top songs"} action={all ? "Top songs" : "See all"} onAction={browseId ? () => setAll(!all) : undefined} />
    {all && <Loading page={full} label="Songs" />}
    {!songs.length && (!all || full.data) && <Heading title="No songs found" />}
  </>} footer={<View style={{ paddingBottom: 24 }}>
    {([["Albums", releases.albums], ["Singles & EPs", releases.singles]] as const).map(([kind, items]) => !!items.length && <View key={kind}>
      <SectionHeading title={kind} action="See all" onAction={artist && mayHaveMore(artist.items)
        ? () => screen.go({ kind: "savedAlbums", id: browseId, title }) : undefined} />
      <Cards screen={screen} tiles={providerTiles(items, "album")} />
    </View>)}
    {!!albums.data?.items.length && <Cards screen={screen} title="In your library" tiles={localTiles(albums.data.items, "album")} />}
    {title !== "Artist" && <ArtistParts screen={screen} name={title} />}
    {artist && <Cards screen={screen} title="Fans also like" tiles={providerTiles(artist.items, "artist").filter(tile => tile.id !== browseId)} />}
    {!!artist?.description && <><Heading title="About" /><Text style={[s.muted, { paddingHorizontal: 16, fontSize: 15, lineHeight: 22 }]}>{artist.description}</Text></>}
    {artist?.origin && <OriginLine origin={artist.origin} />}
  </View>} />;
}
