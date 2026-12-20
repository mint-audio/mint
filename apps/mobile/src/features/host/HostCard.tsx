// Whoever hosts the music lives inside Now Playing, like lyrics: ask for a vibe, the queue fills up, and it says why.
import React, { useEffect, useRef, useState } from "react";
import { ActivityIndicator, Pressable, ScrollView, StyleSheet, View } from "react-native";
import { Switch } from "../../ui/switch";
import { Text, TextInput } from "../../ui/text";
import { LinearGradient } from "expo-linear-gradient";
import { ArrowUp } from "../../ui/icons";
import { HostLogo } from "../../ui/primitives";
import { useReduceMotion } from "../../hooks/useReduceMotion";
import type { NativePlayer } from "../player/engine";
import type { ScreenProps } from "../../types";
import { shade } from "@mint/client/host";
import { HostOrb } from "./HostOrb";
import { useStage } from "../apps/stage";
import { useHost } from "./session";
import { styles as themed } from "../../ui/theme";

const GREEN = "#1be58a";

export function HostCard({ screen, still }: { screen: ScreenProps; /** Out of sight. */ still?: boolean }) {
  const { client, player, offline } = screen;
  const p = player as NativePlayer, stage = useStage(), calm = useReduceMotion();
  const { about, host, person, people, busy, line, said, message, chips } = useHost(client);
  const [speaking, setSpeaking] = useState(false);
  const [text, setText] = useState("");
  const spoken = useRef(said);

  useEffect(() => { void host?.meet(); }, [host, offline]);
  useEffect(() => {
    if (spoken.current === said) return;
    spoken.current = said;
    if (!p.spoken) return;
    setSpeaking(true);
    const timer = setTimeout(() => setSpeaking(false), Math.min(14_000, 1200 + line.split(/\s+/).length * 380));
    return () => clearTimeout(timer);
  }, [said, line, p.spoken]);

  const send = () => { const value = text.trim(); if (value) { setText(""); void host?.ask(value); } };
  const status = busy ? "Picking something for you…" : message || line || "Tell me what you want to hear, or let me pick.";
  if (!about || !host) return null;
  const { name, colors: [color] } = about, ink = { color };
  return <View style={s.card}>
    <LinearGradient colors={[shade(color, 1.22), color, shade(color, .62)]} start={{ x: 0, y: 0 }} end={{ x: 1, y: 1 }} style={StyleSheet.absoluteFill} />
    <View style={s.head}>
      <Text accessibilityRole="header" style={s.title}>{name}</Text>
      <ScrollView horizontal showsHorizontalScrollIndicator={false} contentContainerStyle={s.personas}>
        {people.map(item => <Pressable key={item.id} accessibilityRole="radio" accessibilityState={{ checked: item.id === person?.id }}
          onPress={() => host.choose(item.id)}
          style={[s.persona, item.id === person?.id && s.personaOn]}>
          <Text style={[s.personaText, item.id === person?.id && ink]}>{item.name}</Text>
        </Pressable>)}
      </ScrollView>
    </View>
    <View style={s.stage}>
      <HostOrb state={busy ? "thinking" : speaking ? "speaking" : "idle"} size={120} still={calm || still} />
      <Text accessibilityLiveRegion="polite" style={s.line}>{status}</Text>
    </View>
    <ScrollView horizontal showsHorizontalScrollIndicator={false} contentContainerStyle={s.chips} style={{ marginHorizontal: -16 }}>
      <Pressable accessibilityRole="button" disabled={busy} onPress={() => void stage.dj().then(mixes => { if (!mixes) void host.ask(); })} style={({ pressed }) => [s.chip, s.pick, pressed && s.pressed]}>
        {busy ? <ActivityIndicator size="small" color={color} /> : <HostLogo size={16} color={color} />}
        <Text style={[s.chipText, ink]}>Let {name} pick</Text>
      </Pressable>
      {chips.map(chip => <Pressable key={chip.id} accessibilityRole="button" disabled={busy}
        onPress={() => void host.ask({ chip: chip.id })} style={({ pressed }) => [s.chip, pressed && s.pressed]}>
        <Text style={s.chipText}>{chip.label}</Text>
      </Pressable>)}
    </ScrollView>
    <View style={s.ask}>
      <TextInput value={text} onChangeText={setText} onSubmitEditing={send} returnKeyType="send" editable={!busy}
        placeholder="Ask for a vibe, artist or era" placeholderTextColor="rgba(255,255,255,0.6)" style={s.input}
        accessibilityLabel={`Ask the ${name}`} />
      <Pressable accessibilityRole="button" accessibilityLabel={`Send to ${name}`} disabled={!text.trim() || busy} onPress={send}
        style={[s.send, !text.trim() && { opacity: 0.4 }]}><ArrowUp size={18} color={color} strokeWidth={3} /></Pressable>
    </View>
    <View style={s.talk}>
      <Text style={s.talkText}>Talk between songs</Text>
      <Switch accessibilityLabel={`${name} talks between songs`} value={p.spoken} onValueChange={spoken => p.configure({ spoken })}
        trackColor={{ true: GREEN, false: "rgba(255,255,255,0.25)" }} thumbColor="#fff" />
    </View>
    <Text style={s.note}>You’re talking with an AI {name}. It picks from your library and history. Don’t include sensitive data.</Text>
  </View>;
}

const s = themed(() => ({
  card: { borderRadius: 16, padding: 16, overflow: "hidden", gap: 14 },
  head: { flexDirection: "row", alignItems: "center", gap: 12 },
  title: { color: "#fff", fontSize: 16, fontWeight: "800" },
  personas: { gap: 6 },
  persona: { paddingHorizontal: 12, height: 30, borderRadius: 15, justifyContent: "center", backgroundColor: "rgba(255,255,255,0.14)" },
  personaOn: { backgroundColor: "#fff" },
  personaText: { color: "#fff", fontSize: 13, fontWeight: "700" },
  stage: { alignItems: "center", gap: 10 },
  line: { color: "#fff", fontSize: 18, lineHeight: 24, fontWeight: "700", textAlign: "center" },
  chips: { gap: 8, paddingHorizontal: 16 },
  chip: { flexDirection: "row", alignItems: "center", gap: 6, height: 36, paddingHorizontal: 14, borderRadius: 18, backgroundColor: "rgba(255,255,255,0.16)" },
  pick: { backgroundColor: GREEN },
  pressed: { opacity: 0.7 },
  chipText: { color: "#fff", fontSize: 14, fontWeight: "700" },
  ask: { flexDirection: "row", alignItems: "center", gap: 8, backgroundColor: "rgba(0,0,0,0.22)", borderRadius: 22, paddingLeft: 16, paddingRight: 4, height: 44 },
  input: { flex: 1, color: "#fff", fontSize: 15, height: 44 },
  send: { width: 36, height: 36, borderRadius: 18, backgroundColor: "#fff", alignItems: "center", justifyContent: "center" },
  talk: { flexDirection: "row", alignItems: "center", justifyContent: "space-between" },
  talkText: { color: "#fff", fontSize: 14, fontWeight: "600" },
  note: { color: "rgba(255,255,255,0.65)", fontSize: 11, lineHeight: 15 },
}));
