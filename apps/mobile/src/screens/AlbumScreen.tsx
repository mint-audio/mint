import { creditedArtists } from "@mint/client/playback";
import { ArtistNames } from "../ui/primitives";
// One album page for every album: library albums show the full catalog track list when Mint knows it,
// catalog albums show which songs you already have. Tap any song to play it.
import React from "react";
import { View } from "react-native";
import { Text } from "../ui/text";
import { Layers, Radio } from "../ui/icons";
import { albumRef } from "@mint/client/versions";
import { AlbumVersionsSheet, useVersionsOffered } from "../ui/versions";
import { Sheet, SheetRow, useSheet } from "../ui/sheets";
import { canRadio, onlyLibrary, pluginPlaylist } from "@mint/client/plugins";
import { plural } from "@mint/client/library";
import { alsoOf } from "@mint/client/plugin-links";
import { colors, s } from "../ui/theme";
import { useWash } from "../ui/wash";
import { ActionIcon, CollectionHeader, Heading, Loading, MoreGlyph } from "../ui/headers";
import { catalog, catalogAlbumId, encode, localAlbumPath, providerSong, type Album as CatalogAlbum, type LocalPage, type Song } from "../features/discover/data";
import { AlbumSave, Songs, SongsApart } from "../features/discover/SongList";
import { DownloadButton } from "../features/library/DownloadButton";
import { AddToPlaylist } from "../features/library/controls";
import { importSong, useImportStore } from "../features/catalog/imports";
import { useSources } from "../features/sources";
import { OriginLine } from "../ui/origin";
import { FeatureActions, useAlbumActions } from "../features/plugins/actions";
import { useRadio } from "../features/catalog/radio";
import { usePage } from "../hooks/useRequest";
import type { Props } from "../ui/cards";
import { fromLocal } from "./SearchScreen";

export function Album({ screen }: Props) {
  const { client, route } = screen;
  const id = route.id ?? "";
  const remoteOnly = catalogAlbumId.test(id), linked = !onlyLibrary(useSources());
  const local = usePage<LocalPage>(client, remoteOnly ? "" : localAlbumPath(id));
  const tracks = local.data?.items ?? [];
  const first = tracks[0];
  const link = usePage<{ browseId: string | null }>(client, remoteOnly || !first || !linked ? ""
    : `/api/music/library/album-link?artist=${encode(first.artist)}&album=${encode(local.data?.title || route.title || "")}`);
  const browseId = remoteOnly ? id : link.data?.browseId ?? "";
  const remote = usePage<CatalogAlbum>(client, browseId ? `${catalog}/album/${encode(browseId)}` : "");
  const radio = useRadio(screen), open = useSheet();
  const versions = useVersionsOffered(client, screen.offline);
  const store = useImportStore(), extras = useAlbumActions(id);
  const album = remote.data;
  const loading = remoteOnly ? remote : local;
  const cover = album?.thumbnail_url ?? first?.thumb;
  useWash({ uri: cover && client.url(cover) });
  if (!loading.data) return <Loading page={loading} label="Album" />;

  const full = album?.tracks.map(row => providerSong(row, { albumId: browseId }, album)) ?? [], own = tracks.map(fromLocal);
  // A plugin's own songs, which any listing context lets in.
  const folder = album?.folder?.map(row => providerSong(row, { albumId: browseId }, album)) ?? [];
  const shared = (list: Song[]) => route.song ? list.findIndex(song => [song.videoId, song.library?.trackId, song.listed?.trackId].includes(route.song)) : -1;
  // The catalog may list another version of the album, without the song that was shared.
  const songs = full.length && (shared(full) >= 0 || shared(own) < 0) ? full : own;
  const title = album?.title || local.data?.title || route.title || "Album";
  const playlist = !!album && pluginPlaylist(browseId, album.album_type);
  const artist = album?.artist || first?.artist || (playlist && album.origin?.from) || "";
  const artistRoute = first?.artistId ? { kind: "artist" as const, id: first.artistId, title: artist }
    : album?.artist_ids?.[0] ? { kind: "artist" as const, id: album.artist_ids[0], title: artist } : undefined;
  // Two artists on an album lead to two pages.
  const credited = artistRoute && creditedArtists({ artist, artistId: artistRoute.id, artistIds: album?.artist_ids }), several = !!credited && credited.length > 1;
  const artistId = album?.artist_ids?.[0], seed = canRadio(artistId) ? artistId : undefined;
  const minutes = Math.round(songs.reduce((sum, song) => sum + (song.duration ?? 0), 0) / 60000);
  // As on the web: only when some of its songs are in Mint.
  const asks = versions && (tracks.length > 0 || songs.some(song => !!(song.library?.trackId || song.listed?.trackId)));
  const meta = [playlist ? "Playlist" : album?.album_type || "Album", album?.year, plural(songs.length, "song"), minutes && `${minutes} min`]
    .filter(Boolean).join(" · ");
  return <Songs screen={screen} songs={songs} shared={shared(songs)} onward albumId={album ? browseId : undefined} header={(play, playable) => <>
    <View style={{ paddingHorizontal: 16 }}>
    <CollectionHeader uri={client.url(cover)} title={title} byline={several ? <ArtistNames track={{ artist, artistId: artistRoute!.id, artistIds: album?.artist_ids }} go={screen.go} /> : artist} meta={meta} also={alsoOf(album?.also)} description={album?.description} onByline={artistRoute && !several ? () => screen.go(artistRoute) : undefined}
      disabled={!playable} onPlay={() => play()} onShuffle={() => play(true)}>
      <AlbumSave screen={screen} id={browseId || id} title={title} artist={artist} thumb={album?.thumbnail_url} />
      {playable && <DownloadButton screen={screen} list={{ kind: "album", id: album?.tracks.length ? browseId : id, title, thumb: cover }}
        disabled={!remoteOnly && linked && !link.failed && (!link.data || !!browseId && !album && !remote.failed)} />}
      {playable && <AddToPlaylist screen={screen} title={title} thumb={cover} ids={async () => album?.tracks.length && store
        ? store.albumTracks(browseId, songs.map(importSong)) : tracks.map(track => track.id)} />}
      {(seed || first) && <ActionIcon label={`Start ${title} radio`} disabled={screen.offline}
        onPress={() => void radio(seed ? { artist: seed } : { track: first })}>
        <Radio size={24} color={colors.muted} />
      </ActionIcon>}
      {(asks || extras) && <ActionIcon label={`More options for ${title}`} onPress={() => open(close => <Sheet close={close} title={title}>
        {asks && <SheetRow label="Versions" icon={<Layers size={22} color={colors.strong} />}
          onPress={() => open(done => <AlbumVersionsSheet screen={screen} album={albumRef(id)} close={done} />)} />}
        <FeatureActions screen={screen} kind="album" id={id} title={title} close={close} />
      </Sheet>)}><MoreGlyph /></ActionIcon>}
    </CollectionHeader>
    </View>
    {!songs.length && <Heading title="No songs found" />}
    {album && !album.complete && <Text style={[s.space, s.muted]}>Some songs couldn’t be listed.</Text>}
  </>} footer={<>
    {songs === full && folder.length > 0 && <SongsApart screen={screen} title="Also in this folder" songs={folder} />}
    {album?.origin && <OriginLine origin={album.origin} />}
  </>} />;
}
