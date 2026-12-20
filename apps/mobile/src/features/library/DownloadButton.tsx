// The one Download button for albums, playlists and Liked Songs, and where a list's songs come from.
import { HERE } from "../../desktop/bridge";
import React, { useSyncExternalStore } from "react";
import { Alert, StyleSheet, View } from "react-native";
import { Text } from "../../ui/text";
import { plural } from "@mint/client/library";
import type { Client, ScreenProps, Track } from "../../types";
import { ImportStore } from "../../services/catalog";
import { ActionIcon, DownloadGlyph } from "../../ui/headers";
import { ArrowDownCircle } from "../../ui/icons";
import { SheetRow } from "../../ui/sheets";
import { colors as c, styles as themed } from "../../ui/theme";
import { catalog, catalogAlbumId, encode, localAlbumPath, providerSong, type Album, type LocalPage } from "../discover/data";
import { importSong } from "../catalog/imports";
import { loadPage, loadPages, mergePages, music, playlistPath } from "./data";
import { Unavailable, type DownloadLists, type List, type Source, type Status, type Wanted } from "./downloads";

/** Every song of a list. Album songs that aren't in Mint yet are added the way pressing Play on the album does. */
export function listSongs(client: Client) {
  // A store of its own: the app's store announces every song it can't add, also on quiet later tries.
  const store = new ImportStore({ play: () => undefined, append: () => undefined, fetcher: client.fetch });
  async function album(id: string): Promise<Wanted[]> {
    if (!catalogAlbumId.test(id)) {
      const { items } = await client.request<LocalPage>(localAlbumPath(id));
      return items.map(track => ({ id: track.id, track }));
    }
    const page = await client.request<Album>(`${catalog}/album/${encode(id)}`);
    const songs = page.tracks.map(row => providerSong(row, { albumId: id }, page)).filter(song => song.context);
    const imports = songs.map(importSong);
    let added: Promise<void> | undefined;
    return songs.map((song, i) => ({
      id: song.listed?.trackId, videoId: song.videoId!,
      async add(): Promise<Track> {
        await (added ??= store.addAlbum(id, imports));
        if (store.status(imports[i]) === "unavailable") throw new Unavailable();
        let timer: ReturnType<typeof setTimeout> | undefined;
        const late = new Promise<never>((_, reject) => { timer = setTimeout(() => reject(new Error("This song isn't ready yet.")), 180000); });
        try {
          const item = await Promise.race([store.ensurePlayable(imports[i], song.context!), late]);
          return { id: item.id, title: item.title, artist: item.artist ?? song.artist, album: item.album ?? song.album, thumb: item.thumb ?? song.thumb,
            duration: item.duration ?? song.duration, artistId: item.artistId, albumId: item.albumId, explicit: item.explicit ?? song.explicit, origin: song.origin };
        } finally { clearTimeout(timer); }
      },
    }));
  }
  /** The last 50 songs played, then the newest likes. */
  async function auto() {
    const [history, likes] = await Promise.all([loadPage(client, `${music}/history`, 0), loadPages(client, `${music}/likes`, 0, 9)]);
    const recent = new Map(history.rows.map(row => [row.track.id, row]));
    return [...[...recent.values()].slice(0, 50), ...mergePages(likes).rows];
  }
  return {
    async songs({ kind, id = "" }: Source): Promise<Wanted[]> {
      if (kind === "album") return album(id);
      if (kind === "auto") return (await auto()).map(({ track, playable }) => ({ id: track.id, track: playable ? track : undefined }));
      const { rows } = mergePages(await loadPages(client, kind === "likes" ? `${music}/likes` : playlistPath(id)));
      return rows.map(({ track, playable }) => ({ id: track.id, track: playable ? track : undefined }));
    },
    stop() { store.dispose(); },
  };
}

export function statusText({ state, saved, total }: Status) {
  if (state === "saved") return plural(total, "song");
  if (state === "wifi") return "Waiting for Wi-Fi";
  return total ? `${saved} of ${total}` : "Waiting";
}

/** Asks before one song uses mobile data. Unlike a list, it is wanted now, so it doesn't wait. */
export const allowMobileData = () => new Promise<boolean>(resolve => Alert.alert("Download with mobile data?", "Downloads are set to Wi-Fi only.", [
  { text: "Cancel", style: "cancel", onPress: () => resolve(false) }, { text: "Download", onPress: () => resolve(true) },
]));

export const sizeText = (bytes: number) => bytes >= 999.5e6 ? `${(bytes / 1e9).toFixed(1)} GB` : `${Math.ceil(bytes / 1e6)} MB`;

export function useDownloadLists(lists: DownloadLists) {
  useSyncExternalStore(lists.subscribe, lists.snapshot, lists.snapshot);
  return lists;
}

/** What pressing Download does now, and how far it is. */
export function useDownload(screen: ScreenProps, list: List, disabled?: boolean) {
  const { offline, notify } = screen;
  const lists = useDownloadLists(screen.lists);
  const status = lists.status(list);
  const saved = status?.state === "saved";
  const mobile = [{ text: "Use mobile data", onPress: () => lists.useMobileData() }];
  function press() {
    if (!status) {
      lists.keep(list);
      if (lists.needsWifi()) Alert.alert("Download with mobile data?", "Otherwise it starts when you're on Wi-Fi.", [{ text: "Wait for Wi-Fi", style: "cancel" }, ...mobile]);
      else notify(`Downloading “${list.title}”`);
      return;
    }
    Alert.alert(saved ? "Remove download?" : "Stop downloading?", `“${list.title}” will be removed from this ${HERE}.`, [
      { text: "Keep", style: "cancel" },
      ...status.state === "wifi" ? mobile : [],
      { text: "Remove", style: "destructive", onPress: () => void lists.drop(list).catch(() => notify("Couldn't remove everything. Try again.")) },
    ]);
  }
  return { status, saved, press, off: !status && (disabled || offline) };
}

/** Download in the menu of a list. */
export function DownloadRow({ screen, list, disabled, close }: { screen: ScreenProps; list: List; disabled?: boolean; close(): void }) {
  const { status, saved, press, off } = useDownload(screen, list, disabled);
  return <SheetRow label={!status ? "Download" : saved ? "Remove download" : "Stop downloading"} detail={status && statusText(status)} disabled={off}
    icon={<ArrowDownCircle size={22} color={saved ? c.mint : c.strong} />} onPress={() => { close(); press(); }} />;
}

export function DownloadButton({ screen, list, disabled }: { screen: ScreenProps; list: List; disabled?: boolean }) {
  const { status, saved, press, off } = useDownload(screen, list, disabled);
  return <View>
    <ActionIcon label={!status ? `Download ${list.title}` : saved ? `${list.title} is downloaded. Remove` : `Downloading ${list.title}, ${statusText(status)}. Stop`}
      disabled={off} onPress={press}><DownloadGlyph done={saved} /></ActionIcon>
    {status && !saved && <Text style={s.status} numberOfLines={1}>{statusText(status)}</Text>}
  </View>;
}

const s = themed(() => ({
  // Under the icon: the row has no room beside it on a small phone.
  status: { position: "absolute", top: 38, left: -31, width: 110, textAlign: "center", color: c.muted, fontSize: 11 },
}));
