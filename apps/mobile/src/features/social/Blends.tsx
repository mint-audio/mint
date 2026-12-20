import React, { useCallback, useRef, useState } from "react";
import { useFocusEffect } from "@react-navigation/native";
import { FlatList, Pressable, View } from "react-native";
import { Text } from "../../ui/text";
import type { BlendPreview, BlendSummary, BlendView } from "../../../../web/src/browser/blend-state";
import type { ScreenProps } from "../../types";
import { coverUrls, plural } from "@mint/client/library";
import { Button, PlaylistArt } from "../../ui/primitives";
import { Join, s } from "./controls";

/** Make, join and find Blends. Each one opens as its own page. */
export default function Blends({ client, go, route }: ScreenProps) {
  const [list, setList] = useState<BlendSummary[]>();
  const [preview, setPreview] = useState<BlendPreview>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const sequence = useRef(0);
  const load = useCallback(async function load<T>(path: string, accept: (result: T) => void, data?: object) {
    const token = ++sequence.current;
    setBusy(true);
    setError(undefined);
    try {
      const result = await client.request<T>(`/api/blends${path}`, data ? "POST" : "GET", data);
      if (sequence.current === token) accept(result);
    } catch (e) {
      if (sequence.current === token) setError(e instanceof Error ? e.message : "Couldn’t load Blends.");
    } finally {
      if (sequence.current === token) setBusy(false);
    }
  }, [client]);
  const showList = useCallback(() => {
    setPreview(undefined);
    return load<{ blends: BlendSummary[] }>("", result => setList(result.blends));
  }, [load]);
  const find = (code: string) => {
    setPreview(undefined);
    void load<BlendPreview>(`/preview/${encodeURIComponent(code)}`, setPreview);
  };
  /** An invite link's code, shown once. */
  const invite = useRef(route.id === "blendInvite" ? route.code : undefined);
  useFocusEffect(useCallback(() => {
    let here = true;
    void showList().then(() => {
      if (!here || !invite.current) return;
      find(invite.current);
      invite.current = undefined;
    });
    return () => { here = false; sequence.current++; };
  }, [showList]));
  const show = ({ id, name }: { id: string; name: string }) => go({ kind: "blend", id, title: name });
  return <FlatList data={list} keyExtractor={item => item.id} contentContainerStyle={s.page}
    keyboardShouldPersistTaps="handled" refreshing={busy} onRefresh={() => void showList()}
    ListHeaderComponent={<View style={s.stack}>
      <View style={s.card}>
        <Text style={s.title}>Make a Blend</Text>
        <Text style={s.hint}>Invite up to nine people to a daily mix based on your likes and listening history.</Text>
        <Button label="Create Blend" primary disabled={busy} onPress={() => load<BlendView>("", show, {})} />
        <Join kind="Blend" busy={busy} submit={find} />
        {preview && <>
          <Text style={s.name}>{preview.creator.name}’s invite · {preview.memberCount} / 10</Text>
          <Button label="Join Blend" disabled={busy} primary onPress={() => load<BlendView>("/join", show, { code: preview.code })} />
        </>}
        {error && <Text accessibilityRole="alert" style={s.hint}>{error}</Text>}
      </View>
      <Text style={s.title}>Your Blends</Text>
      {!busy && !list && <Button label="Try again" onPress={() => void showList()} />}
      {list?.length === 0 && <Text style={s.hint}>No Blends yet.</Text>}
    </View>}
    renderItem={({ item }) => <Pressable accessibilityRole="button" style={s.row} onPress={() => show(item)}>
      <PlaylistArt size={60} uris={coverUrls(item).map(url => client.url(url)!)} />
      <View style={{ flex: 1 }}>
        <Text style={s.name}>{item.name}</Text>
        <Text numberOfLines={1} style={s.hint}>{item.members.map(m => m.name).join(", ")}</Text>
        <Text style={s.accent}>{item.status === "pending" ? "Waiting for someone to join" :
          `${plural(item.trackCount, "song")}${item.matchPercent == null ? "" : ` · ${item.matchPercent}% match`}`}</Text>
      </View>
    </Pressable>} />;
}
