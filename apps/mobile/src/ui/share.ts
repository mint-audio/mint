// The one Share action: the phone's share sheet with a link to exactly this item on this Mint server.
import { Share } from "react-native";
import { albumPath, artistPath, pluginPath, memberPath, songPath, stationLink } from "@mint/client/links";
import type { Route, ScreenProps, Track } from "../types";

type Screen = Pick<ScreenProps, "client" | "notify">;

async function send({ client, notify }: Screen, title: string, path: string) {
  try {
    await Share.share({ message: `${title}\n${client.server}${path}` });
  } catch { notify("Couldn’t share the link."); }
}

export const shareSong = (screen: Screen, track: Track, /** The catalog album it is shown in. */ albumId?: string) =>
  send(screen, `${track.title} — ${track.artist}`, songPath({ ...track, albumId: albumId ?? track.albumId }));

/** Shares the item a page shows; a playlist's owner shares it from its own Share panel. */
export function sharePage(screen: Screen, { kind, id, page, item }: Route, title: string) {
  if (!id || id.startsWith("musicbrainz:")) return;
  const path = kind === "album" ? albumPath(id) : kind === "artist" ? artistPath(id)
    : kind === "station" ? stationLink(id) : kind === "plugin" && page ? pluginPath(id, page, item) : kind === "member" && !page ? memberPath(id) : undefined;
  return path === undefined ? undefined : (() => send(screen, title, path));
}
