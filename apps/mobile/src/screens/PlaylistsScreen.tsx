// Add songs to a playlist: pick one, or make one. Playlists themselves are managed in Your Library.
import React, { useMemo, useState } from "react";
import { ActivityIndicator, FlatList, Pressable, View } from "react-native";
import { Text } from "../ui/text";
import Ionicons from "@expo/vector-icons/Ionicons";
import { coverUrls, sortLibrary, timeMs } from "@mint/client/library";
import { canEditPlaylist } from "@mint/client/playlists";
import { message, useChanges, useResource, Failure } from "../features/library/hooks";
import { s } from "../features/library/styles";
import { PlaylistForm } from "../features/library/controls";
import { addSongs, playlists, type Collections } from "../features/library/data";
import { Art, Button, Field, PlaylistArt } from "../ui/primitives";
import { colors as c } from "../ui/theme";
import type { Route, ScreenProps } from "../types";

export function PlaylistPicker({ adding, ...screen }: ScreenProps & { adding: NonNullable<Route["adding"]> }) {
  const { client, back, notify } = screen;
  const { change, refresh, revision, busy } = useChanges(screen);
  const library = useResource<Collections>(client, playlists, revision);
  const [query, setQuery] = useState("");
  const [creating, setCreating] = useState(false);
  const items = useMemo(() => sortLibrary((library.data?.collections ?? []).filter(p => !p.rules && canEditPlaylist(p) && p.id !== adding.from)
    .map(p => ({ ...p, kind: "playlist" as const, subtitle: "", at: timeMs(p.updatedAt) })), "all", "recent", query), [library.data, query, adding]);
  const [saving, setSaving] = useState(false);
  async function add(id: string, title: string) {
    setSaving(true);
    try {
      await addSongs(client, id, adding.ids);
      notify(`Added to ${title}`);
      back();
    } catch (error) {
      notify(message(error));
      refresh();
    } finally { setSaving(false); }
  }
  return <FlatList contentContainerStyle={s.list} keyboardShouldPersistTaps="handled"
    data={items} keyExtractor={item => item.id} refreshing={library.loading} onRefresh={refresh}
    ListHeaderComponent={<View style={s.section}>
      <View style={s.row}>
        <Art uri={client.url(adding.thumb)} size={54} />
        <View style={s.grow}><Text style={s.name}>{adding.title}</Text><Text style={s.muted}>{adding.detail}</Text></View>
        {saving && <ActivityIndicator color={c.mint} />}
      </View>
      {creating ? <PlaylistForm fixed close={() => setCreating(false)} busy={busy || saving}
        save={data => change(playlists, "POST", data, ({ id }) => { setCreating(false); void add(id, data.title); })} />
        : <View style={s.wrap}><Button label="+ Playlist" primary onPress={() => setCreating(true)} /></View>}
      <Field label="Find a playlist" value={query} change={setQuery} />
      <Failure error={library.error} retry={refresh} />
    </View>}
    renderItem={({ item }) => <Pressable accessibilityRole="button" accessibilityLabel={`Add to ${item.title}`} style={s.cell} disabled={busy || saving}
      onPress={() => void add(item.id, item.title)}>
      <PlaylistArt uris={coverUrls(item).map(url => client.url(url)!)} size={58} />
      <View style={s.grow}>
        <Text style={s.name} numberOfLines={2}>{item.title}</Text>
        {item.role === "editor" && <Text style={s.muted}>Shared with you</Text>}
      </View>
      <Ionicons name="add-circle-outline" size={26} color={c.mint} />
    </Pressable>}
    ListEmptyComponent={library.loading || library.error ? null : <Text style={s.muted}>{query ? "No matches." : "No playlists here yet."}</Text>} />;
}
