import { useState } from "react";
import { FlatList, Pressable, StyleSheet, View } from "react-native";
import { Text } from "../ui/text";
import Ionicons from "@expo/vector-icons/Ionicons";
import type { ScreenProps } from "../types";
import { filterReleases, hasBothKinds, releaseFilters, releaseLabel } from "@mint/client/releases";
import { catalog, encode, type Releases as ReleaseList } from "../features/discover/data";
import { usePage } from "../hooks/useRequest";
import { Loading, Tabs } from "../ui/headers";
import { Art } from "../ui/primitives";
import { colors as c, styles as themed } from "../ui/theme";

/** Every album, single and EP of one artist, newest first. */
export function Releases({ client, go, route, offline }: ScreenProps) {
  const page = usePage<ReleaseList>(client, `${catalog}/artist/${encode(route.id ?? "")}/releases`);
  const [filter, setFilter] = useState(0);
  const items = page.data?.items ?? [];
  return <FlatList data={filterReleases(items, releaseFilters[filter][0])} keyExtractor={item => item.provider_id} contentContainerStyle={{ gap: 14, paddingBottom: 24 }}
    ListHeaderComponent={hasBothKinds(items) ? <Tabs labels={releaseFilters.map(([, label]) => label)} active={filter} select={setFilter} /> : null}
    ListEmptyComponent={page.data ? <Text style={[s.text, { padding: 22 }]}>No releases found.</Text>
      : offline ? <Text style={[s.text, { padding: 22 }]}>Connect to Mint to see every release.</Text> : <Loading page={page} label="Releases" />}
    ListFooterComponent={page.data && !page.data.complete ? <Text style={{ color: c.muted, padding: 16 }}>These are the newest {items.length} releases.</Text> : null}
    renderItem={({ item }) => <AlbumRow title={item.title} detail={releaseLabel(item)} uri={client.url(item.thumbnail_url)}
      onPress={() => go({ kind: "album", id: item.provider_id, title: item.title })} />} />;
}

function AlbumRow({ title, detail, uri, onPress }: { title: string; detail: string; uri?: string; onPress(): void }) {
  return <Pressable accessibilityRole="button" style={s.row} onPress={onPress}>
    <Art size={68} uri={uri} />
    <View style={{ flex: 1 }}><Text numberOfLines={2} style={s.text}>{title}</Text>
      <Text style={{ color: c.muted }}>{detail}</Text></View>
    <Ionicons name="chevron-forward" color={c.muted} size={20} />
  </Pressable>;
}

export const s = themed(() => ({
  text: { fontSize: 16, color: c.text, fontWeight: "600", flexShrink: 1 },
  row: { minHeight: 52, paddingHorizontal: 16, flexDirection: "row", alignItems: "center", gap: 16 },
}));
