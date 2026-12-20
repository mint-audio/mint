// Help: search, topics and articles, the same ones as at /support in a browser.
import React, { useEffect, useMemo, useState } from "react";
import { ActivityIndicator, Linking, Pressable, ScrollView, View } from "react-native";
import { helpSearch, topics, type HelpArticle, type HelpList, type HelpPage } from "@mint/client/help";
import type { ScreenProps } from "../types";
import { useAssistant, useOpenLink } from "../features/help/assistant";
import { usePage } from "../hooks/useRequest";
import { ChevronRight, ThumbsDown, ThumbsUp } from "../ui/icons";
import { Button, SearchPill } from "../ui/primitives";
import { RichText } from "../ui/richText";
import { Text } from "../ui/text";
import { colors, styles as themed, tint } from "../ui/theme";

export function Help(screen: ScreenProps) {
  return screen.route.id ? <Article {...screen} slug={screen.route.id} /> : <Topics {...screen} />;
}

function Rows({ articles, go }: { articles: HelpArticle[]; go: ScreenProps["go"] }) {
  return <View style={h.rows}>{articles.map((article, at) => <Pressable key={article.slug} accessibilityRole="button" onPress={() => go({ kind: "help", id: article.slug })} style={({ pressed }) => [h.row, !!at && h.line, pressed && { backgroundColor: tint(0.08) }]}>
    <View style={{ flex: 1 }}><Text style={h.name}>{article.title}</Text><Text style={h.note}>{article.summary}</Text></View><ChevronRight size={20} color={colors.muted} /></Pressable>)}</View>;
}
const Failed = ({ retry }: { retry(): void }) => <View style={{ gap: 14, alignItems: "flex-start" }}><Text style={h.note}>The help couldn’t load.</Text><Button label="Try again" onPress={retry} /></View>;

function Topics({ client, go }: ScreenProps) {
  const { data, failed, retry } = usePage<HelpList>(client, "/api/help"), { enabled, open } = useAssistant();
  const [query, setQuery] = useState(""), [found, setFound] = useState<HelpArticle[] | null>(null), wish = query.trim();
  const look = (typing: boolean) => client.request<{ articles: HelpArticle[] }>(helpSearch(wish, typing));
  useEffect(() => {
    if (wish.length < 2) { setFound(null); return; }
    let active = true;
    const timer = setTimeout(() => look(true).then(({ articles }) => { if (active) setFound(articles); }, () => {}), 250);
    // A question that stands for a while counts as asked, so whoever runs this Mint sees what has no answer.
    const asked = setTimeout(() => void look(false).catch(() => {}), 2500);
    return () => { active = false; clearTimeout(timer); clearTimeout(asked); };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [wish]);
  const groups = useMemo(() => topics(data?.articles ?? []), [data]);
  return <ScrollView keyboardShouldPersistTaps="handled" automaticallyAdjustKeyboardInsets contentContainerStyle={h.page}>
    <SearchPill value={query} onChange={setQuery} placeholder="Search the help" />
    {failed && !data ? <Failed retry={retry} /> : !data ? <ActivityIndicator color={colors.mint} /> : found ? <View><Text style={h.topic}>{found.length ? "This may help" : "Nothing about that yet"}</Text>{found.length ? <Rows articles={found} go={go} /> : <Text style={h.note}>Try other words, or ask below.</Text>}</View>
      : groups.map(({ topic, articles }) => <View key={topic}><Text accessibilityRole="header" style={h.topic}>{topic}</Text><Rows articles={articles} go={go} /></View>)}
    {!!data && <View style={{ gap: 10 }}><Text accessibilityRole="header" style={h.topic}>Still stuck?</Text>
      {enabled && <Button primary label="Ask Mint" onPress={() => open()} />}
      <Button label="Report a problem" onPress={() => go({ kind: "report" })} />
      {!!data.contact && <Button label={`Write to ${data.contact}`} onPress={() => void Linking.openURL(`mailto:${data.contact}`).catch(() => {})} />}</View>}
  </ScrollView>;
}

function Article({ client, go, notify, slug }: ScreenProps & { slug: string }) {
  const path = `/api/help/articles/${encodeURIComponent(slug)}`, { data, failed, retry } = usePage<HelpPage>(client, path), open = useOpenLink(client, go);
  const [voted, setVoted] = useState<boolean | null>(null), helpful = voted ?? data?.voted ?? null;
  const vote = (yes: boolean) => void client.request(path, "POST", { helpful: yes }).then(() => setVoted(yes), () => notify("That couldn’t be saved. Try again."));
  return <ScrollView contentContainerStyle={h.page}>
    {failed && !data ? <Failed retry={retry} /> : !data ? <ActivityIndicator color={colors.mint} /> : <>
      <View><Text style={h.kicker}>{data.topic}</Text><Text accessibilityRole="header" style={h.title}>{data.title}</Text><Text style={[h.note, { fontSize: 16, marginTop: 6 }]}>{data.summary}</Text></View>
      <RichText text={data.body} open={open} />
      <View style={h.vote}><Text style={h.name}>{helpful === null ? "Did this help?" : "Thanks for telling us."}</Text><View style={{ flexDirection: "row", gap: 8 }}>
        <Pressable accessibilityRole="button" accessibilityLabel="Yes" accessibilityState={{ selected: helpful === true }} onPress={() => vote(true)} style={[h.thumb, helpful === true && { backgroundColor: colors.mint }]}><ThumbsUp size={19} color={helpful === true ? colors.ink : colors.strong} /></Pressable>
        <Pressable accessibilityRole="button" accessibilityLabel="No" accessibilityState={{ selected: helpful === false }} onPress={() => vote(false)} style={[h.thumb, helpful === false && { backgroundColor: colors.mint }]}><ThumbsDown size={19} color={helpful === false ? colors.ink : colors.strong} /></Pressable></View></View>
      {!!data.more.length && <View><Text accessibilityRole="header" style={h.topic}>More about this</Text><Rows articles={data.more} go={go} /></View>}</>}
  </ScrollView>;
}

const h = themed(() => ({
  page: { paddingHorizontal: 20, paddingTop: 8, paddingBottom: 40, gap: 22 },
  topic: { color: colors.strong, fontSize: 19, fontWeight: "800", marginBottom: 10 },
  rows: { backgroundColor: tint(0.07), borderRadius: 18, overflow: "hidden" },
  row: { flexDirection: "row", alignItems: "center", gap: 12, minHeight: 64, paddingHorizontal: 16, paddingVertical: 12 },
  line: { borderTopWidth: 1, borderTopColor: tint(0.08) },
  name: { color: colors.strong, fontSize: 16, fontWeight: "700" },
  note: { color: colors.muted, fontSize: 14, lineHeight: 20, marginTop: 2 },
  kicker: { color: colors.mint, fontSize: 14, fontWeight: "700" },
  title: { color: colors.strong, fontSize: 32, lineHeight: 37, fontWeight: "800", letterSpacing: -0.8, marginTop: 2 },
  vote: { flexDirection: "row", alignItems: "center", justifyContent: "space-between", borderTopWidth: 1, borderTopColor: tint(0.12), paddingTop: 16 },
  thumb: { width: 46, height: 46, borderRadius: 23, alignItems: "center", justifyContent: "center", backgroundColor: tint(0.12) },
}));
