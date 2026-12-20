import { Row } from "../features/settings/ui";
import { Page, useAction } from "../features/settings/ui";
import { s } from "../features/settings/styles";
import { useState } from "react";
import { View } from "react-native";
import { Text, TextInput } from "../ui/text";
import type { ScreenProps } from "../types";
import { Art } from "../ui/primitives";
import { Button } from "../ui/primitives";
import { colors } from "../ui/theme";

export const categories = [
  ["playback", "Playback or sound"], ["lyrics", "Missing or incorrect lyrics"],
  ["music-info", "Song details or artwork"], ["app", "App problem"], ["other", "Something else"],
] as const;

export function Report({ client, route: { track }, notify, back, offline }: ScreenProps) {
  const [category, setCategory] = useState(track ? "playback" : "app");
  const [message, setMessage] = useState("");
  const [context, setContext] = useState(track ? `${track.title} — ${track.artist}`.slice(0, 300) : "");
  const { busy, run } = useAction(notify);
  return <Page>
    {track && <View style={s.row}>
      <Art uri={client.url(track.thumb)} size={56} />
      <View style={s.grow}><Text style={s.name}>{track.title}</Text><Text style={s.note}>{track.artist}</Text></View>
    </View>}
    <Text style={s.title}>What went wrong?</Text>
    <View style={s.card}>
      {categories.map(([id, label]) => <Row key={id} title={label} checked={category === id} onPress={() => setCategory(id)} />)}
    </View>
    <TextInput accessibilityLabel="Problem description" placeholder="Describe what happened…" multiline maxLength={2000}
      placeholderTextColor={colors.muted} style={[s.input, s.message]} value={message} onChangeText={setMessage} />
    <Text style={s.note}>{message.length} / 2000 · Don’t include passwords or private information.</Text>
    <TextInput accessibilityLabel="Optional context" placeholder="Song or screen (optional)" maxLength={300}
      placeholderTextColor={colors.muted} style={s.input} value={context} onChangeText={setContext} />
    <Text style={s.note}>{offline ? "Connect to Mint to send a report." : "Your server administrators can see this report, your name and your email."}</Text>
    <Button primary label={busy ? "Sending…" : "Send report"} disabled={!message.trim() || busy || offline} onPress={() => run(async () => {
      const response = await client.request<{ id: string }>("/api/issue-reports", "POST", {
        category, message: message.trim(), context: context.trim() || null, trackId: context.trim() ? track?.id : undefined,
      });
      if (!response?.id) throw new Error("Mint could not confirm your report.");
      back();
      notify("Report sent. Thank you!");
    })} />
  </Page>;
}
