import { useState, type ReactNode } from "react";
import { ActivityIndicator, Pressable, StyleSheet, View } from "react-native";
import { Text } from "../../ui/text";
import { Check } from "../../ui/icons";
import { searchesBeyond } from "@mint/client/plugins";
import { emptyHome, STARTERS_PATH, STARTER_TEXT, starterPicks, toggleStarter } from "@mint/client/home";
import { useSources } from "../sources";
import { PluginHint } from "../../ui/origin";
import { usePage } from "../../hooks/useRequest";
import type { ScreenProps } from "../../types";
import { Button, TileArt } from "../../ui/primitives";
import { colors, styles as themed } from "../../ui/theme";
import type { Tile } from "./data";

/** Home before there is anything to show: pictures of artists to pick from, or a way to search without them. */
export function Starters({ screen, reload, children }: { screen: ScreenProps; /** Loads Home again. */ reload(): void; /** Another way to get music. */ children?: ReactNode }) {
  const sources = useSources(), beyond = searchesBeyond(sources), empty = emptyHome(beyond);
  const page = usePage<{ artists: Tile[] }>(screen.client, sources.catalog ? STARTERS_PATH : "");
  const [picked, setPicked] = useState<string[]>([]);
  const [step, setStep] = useState<"pick" | "saving" | "saved" | "skipped">("pick");
  const artists = page.data?.artists ?? [];
  const saving = step === "saving", saved = step === "saved";

  if (saved || step === "skipped" || !sources.catalog || page.failed || page.data && !artists.length) return <View style={s.empty}>
    <Text style={s.title}>{saved ? STARTER_TEXT.saved : empty.title}</Text>
    <Text style={s.text}>{saved ? STARTER_TEXT.savedText : empty.text}</Text>
    {beyond && <Button primary label="Search" onPress={() => screen.go({ kind: "search" })} />}
    {children}
    <PluginHint client={screen.client} />
  </View>;
  if (!page.data) return <ActivityIndicator accessibilityLabel="Loading artists" color={colors.mint} style={{ paddingVertical: 48 }} />;

  const save = async () => {
    setStep("saving");
    try {
      await screen.client.request(STARTERS_PATH, "PUT", starterPicks(artists, picked));
      setStep("saved");
      reload();
    } catch {
      setStep("pick");
      screen.notify("Your artists weren’t saved. Try again.");
    }
  };
  return <View style={{ marginTop: 20 }}>
    <Text accessibilityRole="header" style={s.title}>{STARTER_TEXT.title}</Text>
    <Text style={[s.text, { marginTop: 6 }]}>{STARTER_TEXT.text}</Text>
    <View style={s.grid}>
      {artists.map(artist => {
        const on = picked.includes(artist.id);
        return <Pressable key={artist.id} accessibilityRole="button" accessibilityLabel={artist.title} accessibilityState={{ selected: on, disabled: saving }}
          disabled={saving} onPress={() => setPicked(now => toggleStarter(now, artist.id))} style={({ pressed }) => [s.artist, pressed && { opacity: 0.7 }]}>
          <View style={[s.ring, on && { borderColor: colors.mint }]}>
            <TileArt uri={screen.client.url(artist.imageUrl)} size={88} round />
            {on && <View style={s.check}><Check size={18} strokeWidth={3} color={colors.ink} /></View>}
          </View>
          <Text numberOfLines={1} style={s.name}>{artist.title}</Text>
        </Pressable>;
      })}
    </View>
    <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 10 }}>
      <Button primary label={saving ? "Saving…" : "Done"} disabled={saving || !picked.length} onPress={() => void save()} />
      <Button label="Skip" disabled={saving} onPress={() => setStep("skipped")} />
      {children}
    </View>
  </View>;
}

const s = themed(() => ({
  empty: { marginTop: 16, borderRadius: 16, backgroundColor: colors.surface, padding: 24, gap: 12, alignItems: "flex-start" },
  title: { color: colors.text, fontSize: 24, fontWeight: "700" },
  text: { color: colors.muted, fontSize: 14, lineHeight: 21 },
  grid: { flexDirection: "row", flexWrap: "wrap", marginTop: 18, marginBottom: 8 },
  artist: { width: "33.333%", alignItems: "center", marginBottom: 18 },
  ring: { borderWidth: 4, borderColor: "transparent", borderRadius: 48 },
  check: { position: "absolute", right: 0, bottom: 0, width: 30, height: 30, borderRadius: 15, alignItems: "center", justifyContent: "center", backgroundColor: colors.mint },
  name: { color: colors.text, fontSize: 13, fontWeight: "600", marginTop: 6, maxWidth: "92%" },
}));
