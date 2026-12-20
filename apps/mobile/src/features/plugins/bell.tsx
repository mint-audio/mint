import React, { useEffect } from "react";
import { Pressable, View } from "react-native";
import { currentFeatures, FEATURE_NOTICES, FEATURE_SEEN, featuresSeen, onFeatureNews, readNotices, unseenNotices, type FeatureNotice } from "@mint/client/features";
import type { Client, Route, ScreenProps } from "../../types";
import { Art } from "../../ui/primitives";
import { Sheet, useSheet } from "../../ui/sheets";
import { Text } from "../../ui/text";
import { colors as c, tint } from "../../ui/theme";
import { learnSources } from "../sources";
import { FeatureGlyph } from "./icons";
import { useFeatureData, useFeatures } from "./load";
import { Quietly } from "./page";
import { f } from "./styles";
import { featureRoute } from "./surface";

/** Where a message leads: its page, or the feature's first one. */
export function noticeRoute({ feature: id, page, item }: Pick<FeatureNotice, "feature" | "page" | "item">): Route | undefined {
  const feature = currentFeatures().find(one => one.id === id), at = page ?? feature?.pages.find(({ menu, admin }) => menu && !admin)?.id;
  return feature && at ? featureRoute(feature, at, page ? item : undefined) : undefined;
}
function ago(at: string) {
  const minutes = Math.round((Date.now() - Date.parse(at)) / 60_000);
  return Number.isNaN(minutes) ? "" : minutes < 1 ? "just now" : minutes < 60 ? `${minutes} min ago` : minutes < 1440 ? `${Math.round(minutes / 60)} h ago` : `${Math.round(minutes / 1440)} d ago`;
}

/** Follows what the live connection says about features: a message comes up at once, and a change of the list asks the session. */
export function FeatureNewsHost({ client, notify, go }: { client: Client; notify: ScreenProps["notify"]; go(route: Route): void }) {
  useEffect(() => onFeatureNews(news => {
    if ("list" in news) void client.request<Parameters<typeof learnSources>[1]>("/api/browser-auth/session").then(session => learnSources(client, session), () => {});
    else if ("notice" in news) {
      const { notice } = news, route = noticeRoute(notice);
      notify([notice.title, notice.text].filter(Boolean).join(" · "), route && (() => go(route)), "Open");
    }
  }), [client, notify, go]);
  return null;
}

function Messages({ screen, close }: { screen: ScreenProps; close(): void }) {
  const { client, go } = screen, features = useFeatures(), { data, error, reload } = useFeatureData({ client, path: FEATURE_NOTICES, key: "notices", place: "notices", read: readNotices });
  useEffect(() => { if (data?.some(({ seen }) => !seen)) void client.request(FEATURE_SEEN, "POST", { all: true }).then(featuresSeen, () => {}); else if (data) featuresSeen(); }, [data, client]);
  if (!data) return <View style={{ padding: 20 }}>{error ? <Quietly error={error} again={reload} /> : <Text style={f.note}>Loading…</Text>}</View>;
  if (!data.length) return <Text style={[f.note, f.middle, { paddingVertical: 40 }]}>No messages yet.</Text>;
  return data.map(notice => {
    const owner = features.find(({ id }) => id === notice.feature), route = noticeRoute(notice);
    return <Pressable key={notice.id} accessibilityRole="button" accessibilityLabel={[notice.title, notice.text, !notice.seen && "New"].filter(Boolean).join(", ")} disabled={!route} onPress={() => { close(); go(route!); }} style={({ pressed }) => [f.row, pressed && { backgroundColor: tint(0.08) }]}>
      {notice.picture ? <Art uri={client.url(notice.picture)} size={46} radius={8} /> : <View style={f.glyph}><FeatureGlyph icon={notice.icon ?? owner?.icon ?? "bell"} size={23} color={c.mint} /></View>}
      <View style={[f.grow, { gap: 1 }]}><Text style={f.name}>{notice.title}</Text>{!!notice.text && <Text style={f.note}>{notice.text}</Text>}<Text style={f.over}>{[owner?.name, notice.at && ago(notice.at)].filter(Boolean).join(" · ")}</Text></View>
      {!notice.seen && <View style={f.dot} />}</Pressable>;
  });
}

/** In Home's header, and only where something may send messages. */
export function FeatureBell({ screen }: { screen: ScreenProps }) {
  const unseen = unseenNotices(useFeatures()), open = useSheet();
  if (unseen === undefined || screen.offline) return null;
  return <Pressable accessibilityRole="button" accessibilityLabel={unseen ? `Messages (${unseen} new)` : "Messages"} hitSlop={6} onPress={() => open(close => <Sheet title="Messages" close={close}><Messages screen={screen} close={close} /></Sheet>)} style={({ pressed }) => [f.bell, pressed && { opacity: 0.7 }]}>
    <FeatureGlyph icon="bell" size={21} color={c.strong} />{unseen > 0 && <View style={[f.dot, f.unread]} />}</Pressable>;
}
