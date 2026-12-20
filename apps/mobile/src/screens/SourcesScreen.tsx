// Settings → Where songs come from: how a song's source is chosen, in the same words as in the browser.
import { useRef, useState } from "react";
import { ActivityIndicator, Pressable, View } from "react-native";
import Ionicons from "@expo/vector-icons/Ionicons";
import { CHOOSING, choosingNow, choosingTitle, hasChoice, limitText, mySources, SHARED_COPY, sourceLine, type MySources, type MySourcesChange } from "@mint/client/choosing";
import { moved } from "@mint/client/reorder";
import { s } from "../features/settings/styles";
import { usePage } from "../hooks/useRequest";
import { useWide } from "../hooks/useRoom";
import type { ScreenProps } from "../types";
import { Button } from "../ui/primitives";
import { DragHandle, ReorderList } from "../ui/reorder";
import { Text } from "../ui/text";
import { colors, styles as themed } from "../ui/theme";

const PATH = "/api/sources";
/** Null until the server said so, and on one that can't choose. */
export const useMySources = (client: ScreenProps["client"], offline: boolean) => {
  const page = usePage<unknown>(client, offline ? "" : PATH);
  return { mine: mySources(page.data), failed: page.failed, retry: page.retry };
};

function Option({ title, detail, on, onPress }: { title: string; detail: string; on: boolean; onPress(): void }) {
  return <Pressable accessibilityRole="radio" accessibilityLabel={`${title}. ${detail}`} accessibilityState={{ checked: on }} onPress={onPress}
    style={({ pressed }) => [s.row, s.touch, t.option, pressed && s.pressed]}>
    <View style={s.grow}><Text style={[s.name, on && { color: colors.mint }]}>{title}</Text><Text style={s.note}>{detail}</Text></View>
    <Ionicons name={on ? "checkmark-circle" : "ellipse-outline"} size={24} color={on ? colors.mint : colors.muted} />
  </Pressable>;
}

export function Sources({ client, offline, notify }: ScreenProps) {
  const { mine: loaded, failed, retry } = useMySources(client, offline);
  const [changed, setChanged] = useState<MySources>();
  const wide = useWide(), last = useRef<{ turn: Promise<void>; waiting: number; kept?: MySources }>({ turn: Promise.resolve(), waiting: 0 });
  const mine = changed ?? loaded;
  if (offline) return <Text style={[s.note, t.alone]}>Connect to Mint to see this.</Text>;
  if (!mine) return failed ? <View style={t.alone}><Text accessibilityRole="alert" style={s.error}>This couldn’t be loaded.</Text><Button label="Try again" onPress={retry} /></View>
    : <ActivityIndicator style={t.alone} color={colors.mint} />;
  if (!hasChoice(mine)) return <Text style={[s.note, t.alone]}>This server gets songs from one place, so there is nothing to choose.</Text>;
  // It shows at once. Changes go one after the other, and the last answer is what counts.
  const change = (body: MySourcesChange, shown: MySources) => {
    const work = last.current;
    if (!work.waiting) work.kept = mine;
    work.waiting++;
    setChanged(shown);
    work.turn = work.turn.then(() => client.request<unknown>(PATH, "PUT", body)).then(answer => { work.kept = mySources(answer) ?? work.kept; },
      error => notify(error instanceof Error ? error.message : "That didn’t save. Try again.")).then(() => { if (!--work.waiting) setChanged(work.kept); });
  };
  const own = mine.mayChoose ? mine.mode : null, ordered = own === "order", { sources } = mine;
  const about = CHOOSING.find(({ id }) => id === choosingNow(mine))!;
  const pick = (mode: MySources["mode"]) => { if (mode !== own) change({ mode }, { ...mine, mode }); };
  return <ReorderList data={sources} keys={sources.map(({ id }) => id)} row={ROW} style={{ flex: 1 }} contentContainerStyle={[s.page, { gap: 0 }, wide && { width: "100%", maxWidth: 820, alignSelf: "center" }]}
    onMove={(from, to) => { const next = moved(sources, from, to); change({ order: next.map(({ id }) => id) }, { ...mine, order: next.map(({ id }) => id), sources: next }); }}
    header={<View style={{ gap: 16 }}>
      <Text style={s.note}>When several sources have a song, this decides which one Mint takes.</Text>
      {mine.mayChoose ? <View style={s.card} accessibilityRole="radiogroup" accessibilityLabel="Where songs come from">
        <Option title="Like this server" detail={`${choosingTitle(mine.server.mode)} for now`} on={!own} onPress={() => pick(null)} />
        {CHOOSING.map(({ id, title, detail }) => <Option key={id} title={title} detail={detail} on={own === id} onPress={() => pick(id)} />)}
      </View> : <View style={s.card}><Text style={s.name}>{about.title}</Text><Text style={s.note}>{about.detail.replace(/\.$/, "")}. Whoever runs this server decides.</Text></View>}
      <Text style={s.note}>{[limitText(mine.server.highest), SHARED_COPY].filter(Boolean).join(" ")}</Text>
      <View style={{ gap: 3, marginTop: 4, marginBottom: 6 }}><Text accessibilityRole="header" style={s.title}>{ordered ? "My order" : "Sources"}</Text>
        {ordered && <Text style={s.note}>Drag a source to move it. The first one that has a song is taken.</Text>}</View>
    </View>}
    render={(source, index) => <View style={[s.row, { height: ROW }]}>
      {ordered && <Text style={t.place}>{index + 1}</Text>}
      <View style={s.grow}><Text numberOfLines={1} style={s.name}>{source.name}</Text><Text numberOfLines={2} style={t.line}>{sourceLine(source)}</Text></View>
      {ordered && <DragHandle index={index} label={`Move ${source.name}`} />}
    </View>} />;
}

const ROW = 76;
const t = themed(() => ({
  alone: { padding: 24, gap: 16 },
  option: { paddingHorizontal: 4 },
  place: { color: colors.mint, fontSize: 18, fontWeight: "800", width: 24, textAlign: "center" },
  line: { color: colors.muted, fontSize: 13, lineHeight: 18 },
}));
