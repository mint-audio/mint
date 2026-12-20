// Where a shared link to a song or a playlist goes while Mint finds its page: the song's album, or the playlist it adds to the library.
import React, { useEffect, useState, type ReactNode } from "react";
import { ActivityIndicator, View } from "react-native";
import { Failure, message } from "../features/library/hooks";
import { music } from "../features/library/data";
import type { Route, ScreenProps, Track } from "../types";
import { colors as c } from "../ui/theme";

async function find({ client, downloads, route: { kind, id = "" } }: ScreenProps): Promise<Route> {
  if (kind === "sharedPlaylist") {
    const playlist = await client.request<{ id: string; title: string }>(`${music}/shared-playlists/${encodeURIComponent(id)}`, "POST");
    return { kind: "playlist", id: playlist.id, title: playlist.title };
  }
  const song = downloads.find(track => track.id === id && track.albumId)
    ?? (await client.request<{ items: Track[] }>("/api/player/items", "POST", { ids: [id] })).items[0];
  if (!song?.albumId) throw new Error("This song isn’t available here.");
  return { kind: "album", id: song.albumId, title: song.album, song: song.id };
}

export function LinkScreen({ screen, show }: { screen: ScreenProps; show(route: Route): ReactNode }) {
  const [page, setPage] = useState<Route>();
  const [error, setError] = useState("");
  const [attempt, retry] = useState(0);
  useEffect(() => {
    let active = true;
    setError("");
    find(screen).then(route => { if (active) setPage(route); }, reason => { if (active) setError(message(reason)); });
    return () => { active = false; };
  }, [attempt]);
  if (page) return <>{show(page)}</>;
  return <View style={{ padding: 16 }}>{error ? <Failure error={error} retry={() => retry(n => n + 1)} />
    : <ActivityIndicator color={c.mint} accessibilityLabel="Opening the link" />}</View>;
}
