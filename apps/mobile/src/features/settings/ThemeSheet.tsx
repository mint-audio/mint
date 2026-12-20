// Every theme this phone can wear: Mint's own, yours and what other members share. You can have an AI design one
// here; changing every detail by hand is done in the browser, and what you save there shows up here.
import React, { useState } from "react";
import { ActivityIndicator, Pressable, Share, View } from "react-native";
import { Check } from "../../ui/icons";
import { THEMES, readTheme, themeBrief, themeFromText, withoutCode, type Theme } from "@mint/client/theme";
import { usePage } from "../../hooks/useRequest";
import { useAssistant } from "../help/assistant";
import type { ScreenProps } from "../../types";
import { Backdrop } from "../../ui/backdrop";
import { Button } from "../../ui/primitives";
import { Sheet } from "../../ui/sheets";
import { Text, TextInput } from "../../ui/text";
import { colors, styles as themed, tint } from "../../ui/theme";
import { wear, wornId } from "./theme";

type Listed = { themes: { id: string; theme: unknown; by: string | null }[] };
type Item = { id: string; theme: Theme; about: string };

/** A small window of the app in that theme. */
function Preview({ theme }: { theme: Theme }) {
  const c = theme.colors, round = (size: number) => size * theme.roundness;
  return <View style={{ height: 104, flexDirection: "row", overflow: "hidden", borderRadius: round(10) }}>
    <View style={{ width: 30, backgroundColor: c.bg, alignItems: "center", gap: 7, paddingTop: 10 }}>
      <Text style={{ fontSize: 13, color: c.accent }}>{theme.app.mark || "●"}</Text>
      {[c.accent, c.elevated, c.elevated].map((color, at) => <View key={at} style={{ width: 14, height: 14, backgroundColor: color, borderRadius: round(4) }} />)}
    </View>
    <View style={{ flex: 1, overflow: "hidden", padding: 9, gap: 8 }}>
      <Backdrop theme={theme} scale={0.6} />
      <Text numberOfLines={1} style={{ color: c.text, fontSize: 13, fontWeight: "800" }}>{theme.app.name}</Text>
      <View style={{ flexDirection: "row", gap: 6 }}>{[c.elevated, c.hover, c.elevated].map((color, at) => <View key={at} style={{ flex: 1, aspectRatio: 1, backgroundColor: color, borderRadius: round(6) }} />)}</View>
      <View style={{ height: 3, borderRadius: 2, backgroundColor: c.line }}><View style={{ width: "45%", height: 3, borderRadius: 2, backgroundColor: c.accent }} /></View>
    </View>
  </View>;
}

export function ThemeSheet({ client, offline, notify, close }: Pick<ScreenProps, "client" | "offline" | "notify"> & { close(): void }) {
  const listed = usePage<Listed>(client, "/api/themes");
  const [busy, setBusy] = useState("");
  const [wish, setWish] = useState(""), [answer, setAnswer] = useState(""), [asking, setAsking] = useState(false);
  const on = wornId(), { enabled, open } = useAssistant();
  const pick = async ({ id, theme }: Pick<Item, "id" | "theme">) => {
    setBusy(id);
    // Everything is drawn again in the new theme, this sheet too.
    try { await wear(id, theme); close(); } catch { notify("That theme couldn't be loaded. Try again."); setBusy(""); }
  };
  const create = async () => {
    const theme = themeFromText(answer);
    if (!theme) return notify("That isn't a theme yet. Paste the whole answer, including the braces.");
    setBusy("new");
    try {
      const { id } = await client.request<{ id: string }>("/api/themes", "POST", { theme: withoutCode(theme), shared: false });
      await pick({ id, theme });
    } catch { notify("Your theme couldn't be saved. Check your connection and try again."); setBusy(""); }
  };
  const saved = (listed.data?.themes ?? []).flatMap(({ id, theme, by }): (Item & { own: boolean })[] => {
    const read = readTheme(theme);
    return read ? [{ id, theme: read, own: !by, about: by ? `By ${by}` : "Yours" }] : [];
  });
  const group = (title: string, items: Item[]) => !!items.length && <View key={title}>
    <Text accessibilityRole="header" style={t.section}>{title}</Text>
    <View style={t.grid}>{items.map(item => <Pressable key={item.id} accessibilityRole="button" accessibilityLabel={`Use ${item.theme.name}`} accessibilityState={{ selected: on === item.id }}
      disabled={!!busy} onPress={() => void pick(item)} style={({ pressed }) => [t.card, on === item.id && { borderColor: colors.mint }, pressed && { opacity: 0.8 }]}>
      <Preview theme={item.theme} />
      <View style={t.label}>
        <View style={{ flex: 1 }}><Text numberOfLines={1} style={t.name}>{item.theme.name}</Text><Text numberOfLines={1} style={t.about}>{item.about}</Text></View>
        {busy === item.id ? <ActivityIndicator color={colors.mint} /> : on === item.id && <Check size={18} color={colors.mint} />}
      </View>
    </Pressable>)}</View>
  </View>;
  return <Sheet close={close} title="Themes" tall>
    {group("Comes with Mint", THEMES)}
    {group("Yours", saved.filter(({ own }) => own))}
    {group("From other members", saved.filter(({ own }) => !own))}
    <Text accessibilityRole="header" style={t.section}>Make your own</Text>
    <View style={{ paddingHorizontal: 16, gap: 12, paddingBottom: 24 }}>
      <Text style={t.about}>{enabled ? "Describe it and Mint designs it," : "Describe it and let an AI design it,"} or open Settings → Look in a browser to change every detail. What you save there shows up here.</Text>
      <TextInput accessibilityLabel="What should it feel like?" placeholder="A rainy Tokyo arcade at 2 am" placeholderTextColor={tint(0.45)} value={wish} onChangeText={setWish} style={t.field} />
      {enabled ? <Button primary label="Design it" disabled={!wish.trim()} onPress={() => open(`Make me a theme that feels like this: ${wish.trim()}`, true)} />
        : <Button label="Send the question to an AI" onPress={() => { setAsking(true); void Share.share({ message: themeBrief(wish) }).catch(() => {}); }} />}
      {asking && <>
        <TextInput accessibilityLabel="Paste the answer" placeholder="Paste the answer here" placeholderTextColor={tint(0.45)} multiline value={answer} onChangeText={setAnswer} style={[t.field, { minHeight: 96, textAlignVertical: "top" }]} />
        <Button label={busy === "new" ? "Saving…" : "Use this theme"} disabled={offline || !!busy || !answer.trim()} onPress={() => void create()} />
      </>}
    </View>
  </Sheet>;
}

const t = themed(() => ({
  section: { color: colors.strong, fontSize: 17, fontWeight: "800", paddingHorizontal: 16, paddingTop: 18, paddingBottom: 10 },
  grid: { flexDirection: "row", flexWrap: "wrap", gap: 12, paddingHorizontal: 16 },
  card: { flexBasis: 150, flexGrow: 1, maxWidth: 260, padding: 5, borderRadius: 14, borderWidth: 2, borderColor: "transparent", backgroundColor: colors.raised },
  label: { flexDirection: "row", alignItems: "center", paddingHorizontal: 6, paddingTop: 8, paddingBottom: 4 },
  name: { color: colors.text, fontSize: 14, fontWeight: "700" },
  about: { color: colors.muted, fontSize: 12.5, lineHeight: 18 },
  field: { color: colors.strong, backgroundColor: colors.raised, borderRadius: 12, paddingHorizontal: 14, paddingVertical: 12, fontSize: 15 },
}));
