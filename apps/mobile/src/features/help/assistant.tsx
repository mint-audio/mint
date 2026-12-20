// Ask Mint: the assistant in a sheet. Nothing of it shows on a Mint without one.
import React, { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { ActivityIndicator, KeyboardAvoidingView, Linking, Pressable, ScrollView, useWindowDimensions, View } from "react-native";
import { LinearGradient } from "expo-linear-gradient";
import { askedDetails, createAssistant, ideas, type Assistant } from "@mint/client/assistant";
import { linkTarget } from "@mint/client/links";
import type { Client, Route } from "../../types";
import { linkRoute } from "../../navigation/linkRoute";
import { ArrowUp, Check, History, Plus, Sparkles, Square, Trash2, X } from "../../ui/icons";
import { RichText } from "../../ui/richText";
import { Sheet, useSheet } from "../../ui/sheets";
import { Text, TextInput } from "../../ui/text";
import { colors, styles as themed, tint } from "../../ui/theme";

type Ask = { /** False until Mint says there is one. */ enabled: boolean; busy: boolean; /** `send` sends the words at once. */ open(text?: string, send?: boolean): void };
const Context = createContext<Ask>({ enabled: false, busy: false, open() {} });
export const useAssistant = () => useContext(Context);

/** Where a link of Mint's own leads in this app; pages only the browser has open there. */
export function useOpenLink(client: Client, go: (route: Route) => void) {
  return useCallback((href: string) => {
    if (href.startsWith("/support/")) return go({ kind: "help", id: href.slice(9) });
    if (href === "/support") return go({ kind: "help" });
    if (href === "/app/plan") return go({ kind: "plan" });
    if (href === "/app/settings") return go({ kind: "settings" });
    const target = href.startsWith("/") ? linkTarget(client.server + href) : null;
    if (target) go(linkRoute(target)); else void Linking.openURL(href.startsWith("/") ? client.server + href : href).catch(() => {});
  }, [client, go]);
}

export function AssistantProvider({ client, offline, push, children }: { client: Client; offline: boolean; push: React.RefObject<(route: Route) => void>; children: ReactNode }) {
  const assistant = useMemo(() => createAssistant((path, method, body) => client.request(path, method, body)), [client]);
  const state = useSyncExternalStore(assistant.subscribe, assistant.get, assistant.get), sheet = useSheet();
  useEffect(() => { if (!offline) void assistant.load(); }, [assistant, offline]);
  useEffect(() => () => assistant.fresh(), [assistant]);
  const enabled = !!state.enabled && !offline, { busy } = state;
  const open = useCallback((text = "", send = false) => {
    if (text && !assistant.get().busy) assistant.fresh();
    if (send && text) void assistant.say(text);
    sheet(close => <Talk client={client} assistant={assistant} first={send ? "" : text} go={route => { close(); push.current(route); }} close={close} />);
  }, [assistant, client, push, sheet]);
  return <Context.Provider value={useMemo(() => ({ enabled, busy, open }), [enabled, busy, open])}>{children}</Context.Provider>;
}

export function AssistantButton() {
  const { enabled, busy, open } = useAssistant();
  if (!enabled) return null;
  return <Pressable accessibilityRole="button" accessibilityLabel="Ask Mint" onPress={() => open()} hitSlop={6} style={({ pressed }) => [a.ask, pressed && { opacity: 0.7 }]}>
    {busy ? <ActivityIndicator color={colors.mint} /> : <Sparkles size={21} color={colors.strong} />}</Pressable>;
}

function Talk({ client, assistant, first, go, close }: { client: Client; assistant: Assistant; first: string; go(route: Route): void; close(): void }) {
  const { messages, live, ask, busy, error, left, chats } = useSyncExternalStore(assistant.subscribe, assistant.get, assistant.get);
  const [draft, setDraft] = useState(first), [past, setPast] = useState(false), list = useRef<ScrollView>(null), { height } = useWindowDimensions();
  const open = useOpenLink(client, go);
  const send = (text: string) => { setDraft(""); void assistant.say(text).then(sent => { if (!sent) setDraft(text); }); };
  return <Sheet close={close} title="Ask Mint" tall scroll={false}>
    <KeyboardAvoidingView behavior="padding" keyboardVerticalOffset={height * 0.14 + 56} style={{ flex: 1 }}>
      {past ? <ScrollView contentContainerStyle={{ paddingHorizontal: 12, paddingBottom: 16 }}>
        {chats.length ? chats.map(chat => <View key={chat.id} style={a.chat}>
          <Pressable accessibilityRole="button" style={{ flex: 1, paddingVertical: 12 }} onPress={() => { assistant.open(chat.id); setPast(false); }}><Text numberOfLines={1} style={a.chatTitle}>{chat.title}</Text>
            <Text style={a.small}>{new Date(chat.at).toLocaleDateString()}</Text></Pressable>
          <Pressable accessibilityRole="button" accessibilityLabel={`Delete ${chat.title}`} style={a.round} onPress={() => void assistant.forget(chat.id)}><Trash2 size={18} color={colors.muted} /></Pressable>
        </View>) : <Text style={[a.small, { padding: 12 }]}>No conversations yet.</Text>}
      </ScrollView> : <ScrollView ref={list} keyboardShouldPersistTaps="handled" contentContainerStyle={a.talk} onContentSizeChange={() => list.current?.scrollToEnd({ animated: !!live?.text })}>
        {!messages.length && !busy ? <View style={{ flex: 1, justifyContent: "flex-end", gap: 8 }}>
          <LinearGradient colors={["#3fe0a0", "#1f8fff"]} start={{ x: 0, y: 0 }} end={{ x: 1, y: 1 }} style={a.mark}><Sparkles size={28} color="#000" /></LinearGradient>
          <Text accessibilityRole="header" style={a.title}>What can I do for you?</Text>
          <Text style={[a.small, { fontSize: 15, marginBottom: 8 }]}>Playlists, mixes, themes, questions about Mint. Say it your way.</Text>
          {ideas().map(idea => <Pressable key={idea} accessibilityRole="button" onPress={() => send(idea)} style={({ pressed }) => [a.idea, pressed && { opacity: 0.7 }]}><Text style={a.ideaText}>{idea}</Text></Pressable>)}
        </View> : <>
          {messages.map((said, at) => said.kind === "you" ? <Text key={at} selectable style={a.you}>{said.text}</Text>
            : said.kind === "step" ? <View key={at} style={a.step}>{said.failed ? <X size={16} color={colors.danger} /> : <Check size={16} color={colors.mint} />}<Text style={a.small}>{said.text}</Text></View>
            : said.trouble ? <Text key={at} accessibilityRole="alert" style={a.trouble}>{said.text}</Text> : <RichText key={at} text={said.text} open={open} />)}
          {busy && (live?.text ? <RichText text={live.text} open={open} /> : <View style={a.step}><ActivityIndicator size="small" color={colors.mint} /><Text style={a.small}>{live?.doing || "Thinking"}…</Text></View>)}
          {ask && !busy && <View style={a.card}><Text style={a.chatTitle}>{ask.title}?</Text>
            {askedDetails(ask).map(({ name, value }) => <Text key={name} numberOfLines={2} style={a.small}>{name}  <Text style={{ color: colors.text }}>{value}</Text></Text>)}
            <View style={{ flexDirection: "row", gap: 8, marginTop: 12 }}>
              <Pressable accessibilityRole="button" onPress={() => void assistant.answer(true)} style={[a.choice, { backgroundColor: colors.mint }]}><Text style={{ color: colors.ink, fontWeight: "800", fontSize: 15 }}>Yes, do it</Text></Pressable>
              <Pressable accessibilityRole="button" onPress={() => void assistant.answer(false)} style={a.choice}><Text style={a.chatTitle}>No</Text></Pressable></View></View>}
          {!!error && <Text accessibilityRole="alert" style={{ color: colors.danger, fontSize: 14 }}>{error}</Text>}
        </>}
      </ScrollView>}
      <View style={a.foot}>
        {!past && <View style={a.box}>
          <TextInput accessibilityLabel="Message" placeholder="Ask for anything" placeholderTextColor={tint(0.5)} multiline maxLength={4000} value={draft} onChangeText={setDraft} style={a.input} />
          {busy ? <Pressable accessibilityRole="button" accessibilityLabel="Stop" onPress={() => void assistant.stop()} style={a.round}><Square size={16} color={colors.strong} fill={colors.strong} /></Pressable>
            : <Pressable accessibilityRole="button" accessibilityLabel="Send" disabled={!draft.trim()} onPress={() => send(draft)} style={[a.round, { backgroundColor: colors.mint }, !draft.trim() && { opacity: 0.4 }]}><ArrowUp size={21} color={colors.ink} /></Pressable>}</View>}
        <View style={{ flexDirection: "row", alignItems: "center" }}>
          <Pressable accessibilityRole="button" style={a.tool} onPress={() => { if (!past) void assistant.list(); setPast(!past); }}><History size={16} color={colors.muted} /><Text style={a.small}>{past ? "Back" : "Earlier"}</Text></Pressable>
          {!!messages.length && !past && <Pressable accessibilityRole="button" style={a.tool} onPress={() => assistant.fresh()}><Plus size={16} color={colors.muted} /><Text style={a.small}>New</Text></Pressable>}
          <Text numberOfLines={1} style={[a.small, { flex: 1, textAlign: "right", fontSize: 12 }]}>{left <= 10 ? `${left} left today` : "It can be wrong. Check what matters."}</Text></View>
      </View>
    </KeyboardAvoidingView>
  </Sheet>;
}

const a = themed(() => ({
  ask: { width: 44, height: 44, borderRadius: 22, alignItems: "center", justifyContent: "center", backgroundColor: tint(0.12) },
  talk: { flexGrow: 1, paddingHorizontal: 20, paddingBottom: 16, gap: 14 },
  mark: { width: 56, height: 56, borderRadius: 18, alignItems: "center", justifyContent: "center", marginBottom: 6 },
  title: { color: colors.strong, fontSize: 28, fontWeight: "800", letterSpacing: -0.6 },
  idea: { backgroundColor: tint(0.09), borderRadius: 18, paddingHorizontal: 16, paddingVertical: 14 },
  ideaText: { color: colors.strong, fontSize: 15, fontWeight: "600" },
  you: { alignSelf: "flex-end", maxWidth: "86%", color: colors.strong, fontSize: 16, lineHeight: 22, backgroundColor: tint(0.12), borderRadius: 20, borderBottomRightRadius: 6, paddingHorizontal: 16, paddingVertical: 10, overflow: "hidden" },
  step: { flexDirection: "row", alignItems: "center", gap: 8 },
  small: { color: colors.muted, fontSize: 14 },
  trouble: { color: colors.text, fontSize: 15, lineHeight: 21, backgroundColor: "rgba(255,170,60,0.16)", borderRadius: 14, padding: 14, overflow: "hidden" },
  card: { borderWidth: 1, borderColor: "rgba(255,170,60,0.45)", backgroundColor: tint(0.07), borderRadius: 18, padding: 16 },
  choice: { flex: 1, minHeight: 46, borderRadius: 23, alignItems: "center", justifyContent: "center", backgroundColor: tint(0.14) },
  foot: { paddingHorizontal: 12, paddingTop: 8, borderTopWidth: 1, borderTopColor: tint(0.1) },
  box: { flexDirection: "row", alignItems: "flex-end", backgroundColor: tint(0.1), borderRadius: 26, padding: 4, paddingLeft: 16 },
  input: { flex: 1, color: colors.strong, fontSize: 16, minHeight: 44, maxHeight: 140, paddingVertical: 11 },
  round: { width: 44, height: 44, borderRadius: 22, alignItems: "center", justifyContent: "center" },
  tool: { flexDirection: "row", alignItems: "center", gap: 6, minHeight: 44, paddingHorizontal: 8 },
  chat: { flexDirection: "row", alignItems: "center", paddingLeft: 8 },
  chatTitle: { color: colors.strong, fontSize: 16, fontWeight: "700" },
}));
