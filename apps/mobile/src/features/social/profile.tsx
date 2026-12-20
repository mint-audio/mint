// Your photo and name, and whether others may see what you play, at the top of Settings.
import React, { useContext, useState } from "react";
import { Pressable, View } from "react-native";
import { Text, TextInput } from "../../ui/text";
import * as DocumentPicker from "expo-document-picker";
import { File, Paths } from "expo-file-system";
import { SHARE_LISTENING, photoPath } from "@mint/client/people";
import { SHARE_ARTISTS } from "@mint/client/profiles";
import type { ScreenProps } from "../../types";
import { Button } from "../../ui/primitives";
import { Row, useAction } from "../settings/ui";
import { s } from "../settings/styles";
import { Avatar, PeopleContext, usePeople } from "./avatar";

export function Profile({ client, offline, notify, go }: Pick<ScreenProps, "client" | "offline" | "notify" | "go">) {
  const store = useContext(PeopleContext)?.store, people = usePeople(), me = people?.me;
  const { id, email } = client.user, name = me?.name ?? client.user.name;
  const [draft, setDraft] = useState<string>();
  const { busy, run } = useAction(notify);
  const closed = busy || offline;
  async function pick() {
    const result = await DocumentPicker.getDocumentAsync({ type: "image/*", copyToCacheDirectory: true });
    if (result.canceled) return;
    const file = new File(result.assets[0].uri);
    try {
      const response = await client.fetch("/api/profile/photo", { method: "PUT", body: await file.bytes(), signal: AbortSignal.timeout(60_000) });
      if (!response.ok) throw new Error((await response.json().catch(() => null) as { error?: string } | null)?.error ?? "Couldn’t save the photo. Try again.");
    } finally { if (file.uri.startsWith(Paths.cache.uri) && file.exists) file.delete(); }
    await store!.load();
  }
  return <View style={s.card}>
    <View style={s.row}>
      <Pressable accessibilityRole="button" accessibilityLabel="Change photo" disabled={!me || closed} onPress={() => void run(pick)}
        style={({ pressed }) => pressed && { opacity: 0.6 }}>
        <Avatar person={{ userId: id, name: name.trim() || email }} size={64} />
      </Pressable>
      <View style={s.grow}>
        <Text style={s.title}>{name}</Text>
        <Text style={s.note} selectable>{email}</Text>
        <Text style={s.note} selectable>{offline ? "Offline · " : ""}{client.server}</Text>
      </View>
    </View>
    {/* A server from before profiles has no `me`. */}
    {me && store && <>
      {draft === undefined ? <View style={s.controls}>
        {me.shareArtists !== undefined && <Button primary label="View profile" disabled={offline} onPress={() => go({ kind: "member", id, title: "Profile" })} />}
        <Button label={busy ? "Saving…" : "Change photo"} disabled={closed} onPress={() => void run(pick)} />
        {photoPath(people, id) && <Button label="Remove photo" disabled={closed} onPress={() => void run(store.removePhoto)} />}
        <Button label="Edit name" disabled={closed} onPress={() => setDraft(name)} />
      </View> : <>
        <TextInput style={s.input} value={draft} onChangeText={setDraft} maxLength={80} autoFocus accessibilityLabel="Your name" editable={!busy} />
        <View style={s.controls}>
          <Button primary label={busy ? "Saving…" : "Save"} disabled={closed || !draft.trim()}
            onPress={() => void run(async () => { await store.saveProfile({ name: draft.trim() }); setDraft(undefined); })} />
          <Button label="Cancel" disabled={busy} onPress={() => setDraft(undefined)} />
        </View>
      </>}
      <Row icon="people-outline" title={SHARE_LISTENING.title} detail={SHARE_LISTENING.detail} checked={me.shareListening} disabled={closed}
        onPress={() => void run(() => store.saveProfile({ shareListening: !me.shareListening }))} />
      {me.shareArtists !== undefined && <Row icon="star-outline" title={SHARE_ARTISTS.title} detail={SHARE_ARTISTS.detail} checked={me.shareArtists} disabled={closed}
        onPress={() => void run(() => store.saveProfile({ shareArtists: !me.shareArtists }))} />}
    </>}
  </View>;
}
