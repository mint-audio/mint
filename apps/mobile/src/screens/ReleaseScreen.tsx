import { s } from "../ui/theme";
import { useEffect, useState } from "react";
import { FlatList, View } from "react-native";
import { Text } from "../ui/text";
import { Button } from "../ui/primitives";
import { Props } from "../ui/cards";
import { Heading, Loading } from "../ui/headers";

export type Occurrence = {
  title: string; artist: string; track_id: string; medium_id: string; provider_id: string;
  track_artist_identity_status: string; track_artist_id: string | null; duration_ms: number | null;
  is_data_track: boolean; is_pregap: boolean;
};

export type Snapshot = {
  key: string; release_id: string; release_title: string | null; album_revision: string; artist: string;
  generation: string; occurrence_count: number; tracks: Occurrence[]; offset: number; next_offset: number | null;
};

export function Release({ screen, id }: Props & { id: string }) {
  const client = screen.client;
  const [page, setPage] = useState<Snapshot>();
  const [previous, advance] = useState<Snapshot>();
  const [failed, setFailed] = useState(false);
  const [attempt, retry] = useState(0);
  const [states, setStates] = useState<Record<number, string>>({});
  useEffect(() => {
    let active = true;
    setFailed(false);
    const offset = previous?.next_offset ?? 0;
    const body = previous ? { key: id, generation: previous.generation, offset } : { key: id };
    client.request<Snapshot>("/api/music/catalog/album", "POST", body).then(next => {
      if (!active) return;
      const end = offset + next.tracks.length;
      if (next.key !== id || next.offset !== offset || !next.release_id || !/^[a-f0-9]{64}$/.test(next.generation) ||
        end > next.occurrence_count || next.next_offset !== (end < next.occurrence_count ? end : null) ||
        (previous && (next.release_id !== previous.release_id || next.generation !== previous.generation ||
          next.album_revision !== previous.album_revision || next.occurrence_count !== previous.occurrence_count))) {
        throw new Error("Album changed");
      }
      setPage({ ...next, tracks: [...previous?.tracks ?? [], ...next.tracks] });
    }).catch(() => { if (active) setFailed(true); });
    return () => { active = false; };
  }, [client, id, previous, attempt]);

  async function request(item: Occurrence, offset: number) {
    if (!page) return;
    const status = (value: string) => setStates(old => ({ ...old, [offset]: value }));
    status("Sending…");
    try {
      await client.request("/api/music/acquisition/requests", "POST", {
        releaseGroupId: id.slice("musicbrainz:global:album:".length), releaseId: page.release_id,
        generation: page.generation, offset, mediumId: item.medium_id, trackId: item.track_id, recordingId: item.provider_id,
      });
      status("Requested");
    } catch { status(""); screen.notify("That request didn’t go through. Try again."); }
  }
  return <FlatList data={page?.tracks ?? []} keyExtractor={(_, i) => String(i)} contentContainerStyle={s.list}
    ListHeaderComponent={page ? <Heading title={page.release_title || screen.route.title || "Release"} subtitle={page.artist} /> : null}
    ListFooterComponent={!page || page === previous || failed ?
      <Loading label="Album" page={{ failed, retry: () => retry(x => x + 1) }} /> :
      page.next_offset !== null ? <Button label="Load more" onPress={() => advance(page)} /> : null}
    renderItem={({ item, index }) => {
      const eligible = page?.release_title?.trim() && item.track_artist_identity_status === "verified" &&
        item.track_artist_id && item.track_artist_id !== "00000000-0000-0000-0000-000000000000" && item.artist.trim() &&
        item.is_pregap === false && item.is_data_track === false && item.duration_ms !== null &&
        item.duration_ms >= 500 && item.duration_ms <= 3600000 && item.medium_id && item.track_id;
      return <View style={s.song}>
        <Text style={s.rank}>{index + 1}</Text>
        <View style={s.grow}><Text style={s.label}>{item.title}</Text><Text style={s.muted}>{item.artist}</Text></View>
        {eligible && !states[index] ? <Button label="Request" disabled={screen.offline} onPress={() => request(item, index)} /> :
          <Text style={s.muted}>{states[index] || "Unavailable"}</Text>}
      </View>;
    }} />;
}
